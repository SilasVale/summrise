//! The bounded frame budget: the encoded ceiling, the OS RSS guard and the
//! in-flight rings, with no fps cap.
//!
//! Split from `ops_frames.rs` by cluster.

use super::{
    Degraded, FallbackTier, FrameDecision, FrameGap, ENCODED_FRAME_CEILING_BYTES,
    MAX_DECODED_IN_FLIGHT, MAX_ENCODED_IN_FLIGHT, RSS_GUARD_BYTES,
};

/// The bounded frame budget. It enforces ceiling, guard and in-flight rings without capping fps.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct FrameBudget {
    tier: FallbackTier,
    last_seq: Option<u64>,
    encoded_in_flight: usize,
    decoded_in_flight: usize,
    dropped: u64,
}

#[allow(dead_code)]
impl FrameBudget {
    pub fn new(tier: FallbackTier) -> Self {
        Self {
            tier,
            last_seq: None,
            encoded_in_flight: 0,
            decoded_in_flight: 0,
            dropped: 0,
        }
    }

    pub fn tier(&self) -> FallbackTier {
        self.tier
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    fn step_down(&mut self, reason: &'static str) -> Degraded {
        if let Some(next) = self.tier.step_down() {
            self.tier = next;
        }
        Degraded {
            reason,
            transport: self.tier.wire(),
            label: self.tier.label(),
        }
    }

    /// Judge a candidate frame. `rss_bytes` is the measured OS working set; callers on hosts
    /// without a local RSS reader pass the value published by the supervisor (M1-T3 measures it).
    pub fn evaluate(&mut self, encoded_len: usize, rss_bytes: u64, seq: u64) -> FrameDecision {
        let last = self.last_seq;
        self.last_seq = Some(seq);

        if rss_bytes >= RSS_GUARD_BYTES {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "rss-guard");
            let degraded = self.step_down("memory-pressure");
            return FrameDecision::Dropped { gap, degraded };
        }
        if encoded_len > ENCODED_FRAME_CEILING_BYTES {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "frame-overrun");
            let degraded = self.step_down("encoded-frame-ceiling");
            return FrameDecision::Dropped { gap, degraded };
        }
        if self.encoded_in_flight >= MAX_ENCODED_IN_FLIGHT {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "encoded-ring-full");
            let degraded = self.step_down("backpressure");
            return FrameDecision::Dropped { gap, degraded };
        }
        if self.decoded_in_flight >= MAX_DECODED_IN_FLIGHT {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "decoded-ring-full");
            let degraded = self.step_down("backpressure");
            return FrameDecision::Dropped { gap, degraded };
        }

        let gap = last.and_then(|previous| {
            (seq > previous.saturating_add(1)).then(|| {
                FrameGap::between(
                    previous.saturating_add(1),
                    seq.saturating_sub(1),
                    "frame-gap",
                )
            })
        });
        self.encoded_in_flight += 1;
        FrameDecision::Accepted { gap }
    }

    /// A decoded frame is admitted only while the decoded ring has room; the encoded copy is
    /// released when the viewer acknowledges the frame id.
    pub fn reserve_decoded(&mut self) -> bool {
        if self.decoded_in_flight >= MAX_DECODED_IN_FLIGHT {
            false
        } else {
            self.decoded_in_flight += 1;
            true
        }
    }

    pub fn release_decoded(&mut self) {
        self.decoded_in_flight = self.decoded_in_flight.saturating_sub(1);
    }

    pub fn release_encoded(&mut self) {
        self.encoded_in_flight = self.encoded_in_flight.saturating_sub(1);
    }
}

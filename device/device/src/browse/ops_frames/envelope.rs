//! The `ops.frames.v1` envelope: the gap, degradation and empty-state labels, the
//! fields a frame carries, and the budget's accept/drop decision.
//!
//! Split from `ops_frames.rs` by cluster.

use serde::Serialize;
use serde_json::{json, Value};

use super::FallbackTier;

/// A gap is a fact about missing frames, never an invented frame. `from_seq`/`to_seq` are inclusive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameGap {
    pub from_seq: u64,
    pub to_seq: u64,
    pub count: usize,
    pub reason: &'static str,
}

#[allow(dead_code)]
impl FrameGap {
    pub(super) fn between(from: u64, to: u64, reason: &'static str) -> Self {
        Self {
            from_seq: from,
            to_seq: to,
            count: (to.saturating_sub(from) + 1) as usize,
            reason,
        }
    }
}

/// Why the channel stepped down. This is always published next to a `gap`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Degraded {
    pub reason: &'static str,
    pub transport: &'static str,
    pub label: &'static str,
}

/// The E6 empty state. The UI swaps the viewport for install guidance; no button is left dead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EmptyState {
    pub code: &'static str,
    pub key: &'static str,
    pub detail: &'static str,
    pub remedy: &'static str,
}

pub const E6_NO_MANAGED_CHROME: EmptyState = EmptyState {
    code: "E6-no-managed-chrome",
    key: "E6",
    detail: "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
    remedy: "How to install",
};

/// The frame message M1-T2 consumes. `frame.ts` is epoch milliseconds; `frame.bytes` is the
/// **encoded** length; `frame.data` is base64 of the encoded bytes and rides the frame channel
/// (never the event channel). `gap`, `degraded` and `empty_state` are explicit, absent by default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameFields {
    pub frame_id: String,
    pub ts: u64,
    pub seq: u64,
    pub keyframe: bool,
    pub gen: u64,
    pub w: u32,
    pub h: u32,
    pub codec: &'static str,
    pub bytes: usize,
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameEnvelope {
    pub frame: FrameFields,
    pub transport: &'static str,
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<FrameGap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded: Option<Degraded>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_state: Option<EmptyState>,
}

impl FrameEnvelope {
    pub fn new(
        frame: FrameFields,
        tier: FallbackTier,
        gap: Option<FrameGap>,
        degraded: Option<Degraded>,
    ) -> Self {
        Self {
            frame,
            transport: tier.wire(),
            label: tier.label(),
            gap,
            degraded,
            empty_state: None,
        }
    }

    /// A dropped frame is an explicit gap message, never a silent omission: the omitted frame's seq
    /// range and the reason for the tier step-down are both on the wire.
    #[allow(dead_code)]
    pub fn gap(tier: FallbackTier, gap: FrameGap, degraded: Degraded) -> Self {
        Self {
            frame: FrameFields {
                frame_id: "-".to_owned(),
                ts: 0,
                seq: gap.to_seq,
                keyframe: false,
                gen: 0,
                w: 0,
                h: 0,
                codec: tier.codec(),
                bytes: 0,
                data: String::new(),
            },
            transport: tier.wire(),
            label: tier.label(),
            gap: Some(gap),
            degraded: Some(degraded),
            empty_state: None,
        }
    }

    pub fn e6() -> Self {
        Self {
            frame: FrameFields {
                frame_id: "-".to_owned(),
                ts: 0,
                seq: 0,
                keyframe: false,
                gen: 0,
                w: 0,
                h: 0,
                codec: "none",
                bytes: 0,
                data: String::new(),
            },
            transport: "none",
            label: "no managed Chrome pack",
            gap: None,
            degraded: None,
            empty_state: Some(E6_NO_MANAGED_CHROME),
        }
    }

    pub fn into_value(self) -> Value {
        serde_json::to_value(self)
            .unwrap_or_else(|_| json!({ "empty_state": E6_NO_MANAGED_CHROME }))
    }
}

/// The decision for one candidate frame. Dropping is always paired with a gap and a degradation
/// label; acceptance may still carry a gap for a sequence discontinuity.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum FrameDecision {
    Accepted { gap: Option<FrameGap> },
    Dropped { gap: FrameGap, degraded: Degraded },
}

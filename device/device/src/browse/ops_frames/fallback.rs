//! The labelled fallback ladder: which transport/codec the stream degrades to, and
//! the one pure function that picks a tier.
//!
//! Split from `ops_frames.rs` by cluster.

/// The labelled fallback ladder (backend §3). The label is wire data: the UI shows it, so a
/// degraded stream is never mistaken for the target envelope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum FallbackTier {
    /// WebCodecs + hardware H.264 — target ≈25–30 fps @ 1080p (unmeasured locally).
    WebCodecsH264,
    /// WebSocket + WebCodecs H.264 Annex-B chunks when the first transport is blocked.
    WsH264AnnexB,
    /// Baseline: JPEG frames from `Page.captureScreenshot`, I-frame only.
    WsJpeg,
    /// Last resort: `browser.screenshot` every 1.5 s, "polled, not live".
    Poll1500,
}

#[allow(dead_code)]
impl FallbackTier {
    /// Stable wire token for `transport` / `codec` negotiation.
    pub fn wire(self) -> &'static str {
        match self {
            Self::WebCodecsH264 => "webcodecs-h264",
            Self::WsH264AnnexB => "ws-h264-annexb",
            Self::WsJpeg => "ws-jpeg",
            Self::Poll1500 => "poll-1500",
        }
    }

    /// Operator-facing label. A polled stream must say so in the label itself.
    pub fn label(self) -> &'static str {
        match self {
            Self::WebCodecsH264 => "live · WebCodecs H.264",
            Self::WsH264AnnexB => "live · WS H.264",
            Self::WsJpeg => "live · WS JPEG",
            Self::Poll1500 => "polled, not live · 1.5 s",
        }
    }

    /// The `codec` field in a frame message; the polling tier carries no encoded frame.
    pub fn codec(self) -> &'static str {
        match self {
            Self::WebCodecsH264 | Self::WsH264AnnexB => "h264",
            Self::WsJpeg => "jpeg",
            Self::Poll1500 => "none",
        }
    }

    pub fn is_live(self) -> bool {
        !matches!(self, Self::Poll1500)
    }

    /// One step down the labelled ladder. `None` means the ladder is exhausted.
    pub fn step_down(self) -> Option<Self> {
        match self {
            Self::WebCodecsH264 => Some(Self::WsH264AnnexB),
            Self::WsH264AnnexB => Some(Self::WsJpeg),
            Self::WsJpeg => Some(Self::Poll1500),
            Self::Poll1500 => None,
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "webcodecs-h264" => Some(Self::WebCodecsH264),
            "ws-h264-annexb" => Some(Self::WsH264AnnexB),
            "ws-jpeg" => Some(Self::WsJpeg),
            "poll-1500" => Some(Self::Poll1500),
            _ => None,
        }
    }
}

/// Pick the highest tier the measured capabilities allow. `no-hw-encoder` is a recorded result,
/// never an assumed one (§10 measurement plan).
#[allow(dead_code)]
pub fn select_fallback(hw_encoder: bool, annexb_ok: bool, jpeg_ok: bool) -> FallbackTier {
    if hw_encoder {
        FallbackTier::WebCodecsH264
    } else if annexb_ok {
        FallbackTier::WsH264AnnexB
    } else if jpeg_ok {
        FallbackTier::WsJpeg
    } else {
        FallbackTier::Poll1500
    }
}

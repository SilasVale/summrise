//! M1-T1: the device's CDP screencast frame channel (design `ai-ops-master-design.md` §10,
//! `ai-ops-backend-design.md` §3/§5).
//!
//! This is a *frame source*, not an event source: pixels never ride the event channel. It owns the
//! physical bounds (2 MiB **encoded** per frame, 1 GiB OS RSS guard, 16 encoded / 4 decoded frames
//! in flight) and the labelled fallback ladder. There is deliberately **no artificial low-fps cap**:
//! `Page.startScreencast` is started with `everyNthFrame: 1` and native resolution; the only
//! step-downs are measured pressure, an encoded-frame overrun, or a missing capability, each of
//! which emits an explicit `gap` and `degraded.reason` instead of silently dropping bytes.
//!
//! The ≈25–30 fps @ 1080p / hardware-H.264 hypothesis is *not* measured here — that is M1-T3 on
//! 9VH92BJ and 84T3LIN. This module publishes the measured numbers it is given and enforces the
//! ceilings; it never claims a device-verified number locally.
//!
//! A missing pinned managed pack yields the closed `E6 no-managed-chrome` empty state with no dead
//! buttons: the UI receives an empty-state frame, not a viewport that silently never fills.

// Staged M1 seams remain pending the separate split-delete batch. Each retained item carries a
// narrow `#[allow(dead_code)]` so the compiler proves nothing else in this module relies on it.

mod fallback;
pub use self::fallback::FallbackTier;

// Kept for its `browse::ops_frames` path.
#[allow(unused_imports)]
pub use self::fallback::select_fallback;

mod budget;

mod error;
pub use self::error::FrameError;

mod managed;
#[allow(unused_imports)]
pub use self::managed::{pack_version, require_managed_pack};

// The budget keeps its `browse::ops_frames` path.
#[allow(unused_imports)]
pub use self::budget::FrameBudget;

mod constants;

// The bounds keep their `browse::ops_frames` path.
use self::constants::CDP_MAX_MESSAGE_BYTES;
#[allow(unused_imports)]
pub use self::constants::{
    CAST_CACHE_POLL_MS, ENCODED_FRAME_CEILING_BYTES, MANAGED_PACK_VERSION, MAX_DECODED_IN_FLIGHT,
    MAX_ENCODED_IN_FLIGHT, POLL_INTERVAL_MS, RSS_GUARD_BYTES,
};

mod envelope;

// The envelope types keep their `browse::ops_frames` path.
#[allow(unused_imports)]
pub use self::envelope::{
    Degraded, EmptyState, FrameDecision, FrameEnvelope, FrameFields, FrameGap, E6_NO_MANAGED_CHROME,
};

mod fanout;

// The fanout types keep their `browse::ops_frames` path.
#[allow(unused_imports)]
pub use self::fanout::{DeviceFrame, FrameArrival, FrameArrivals, FramePublisher, FramePump};

mod screencast;

// The session types keep their `browse::ops_frames` path even while no caller names them.
#[allow(unused_imports)]
pub use self::screencast::{Screencast, ScreencastEvent, ScreencastFrame, ScreencastParams};

#[cfg(test)]
mod tests;

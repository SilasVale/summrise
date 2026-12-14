//! The frame relay's limits and shared constants: the encoded-frame and message ceilings,
//! the per-feed queue budget, viewer and target-list bounds, the switch rate limit, and the
//! path/protocol names the route and feed modules share. Extracted from `frames.rs`; the
//! compile-time assertions here are the memory bound the hub is sized from.

use std::time::Duration;

/// Mirror of the device's encoded-frame ceiling. Both sides enforce it; the relay never trusts a
/// sender to have applied its own bound.
pub(crate) const ENCODED_FRAME_CEILING_BYTES: usize = 2 * 1024 * 1024;
/// A frame's `data` is base64 of the encoded bytes, so the largest legal string is 4/3 the ceiling,
/// rounded up. Bounding the string (not only the reported `bytes`) is what makes the budget real: a
/// sender that under-reports `bytes` must not be able to put an unbounded payload in the hub.
pub(crate) const FRAME_DATA_CEILING_BYTES: usize = ENCODED_FRAME_CEILING_BYTES.div_ceil(3) * 4;
/// Room for the frame envelope (ids, geometry, codec, transport, label) around `data`.
const FRAME_ENVELOPE_HEADROOM_BYTES: usize = 64 * 1024;
/// The largest message the hub may ever hold. `gap` and `empty_state` are relayed without
/// `normalize`, so the upstream text itself is checked against this before it is parsed.
pub(crate) const MESSAGE_CEILING_BYTES: usize =
    FRAME_DATA_CEILING_BYTES + FRAME_ENVELOPE_HEADROOM_BYTES;
/// One feed's frame queue budget. A slow viewer lags only its own receiver; the feed keeps
/// publishing to the others.
pub(crate) const FEED_BYTE_BUDGET: usize = 16 * 1024 * 1024;
/// One feed's queue, sized by bytes rather than messages: the worst case is bounded at compile
/// time from the largest admitted message, and a full ring drops the oldest message for a slow
/// receiver (`relay_lag`), never for the feed.
pub(crate) const FEED_QUEUE_SLOTS: usize = FEED_BYTE_BUDGET / MESSAGE_CEILING_BYTES;
/// At most this many device screencasts (one feed each) are relayed at once.
pub(crate) const MAX_FEEDS: usize = 4;
/// At most this many viewers share one feed.
pub(crate) const MAX_VIEWERS_PER_FEED: usize = 8;
/// At most this many viewer sockets hold a subscription.
pub(crate) const MAX_VIEWERS_TOTAL: usize = 16;
/// How long a device target list is reused. The list is live state, so it is short; it is also the
/// rate limit for device calls, because every viewer asks through this one cache.
pub(crate) const TARGET_LIST_TTL: Duration = Duration::from_secs(2);
/// One device target-list read is bounded: a hung panel route must not hold a viewer socket.
pub(crate) const TARGET_LIST_TIMEOUT: Duration = Duration::from_secs(2);
/// Bound the message a target list can become.
pub(crate) const MAX_TARGETS_LISTED: usize = 64;
/// Bound on one target-list response body. The device's list is a handful of entries, so a body
/// past this is not a list worth parsing: the read is cut instead of buffered without limit.
pub(crate) const MAX_TARGET_LIST_BYTES: usize = 256 * 1024;
/// Bound on one cached target title or url. They are live page state shown as a label, not a
/// channel for an arbitrary string, so the cache holds a bounded prefix.
pub(crate) const MAX_TARGET_FIELD_CHARS: usize = 512;
/// A target switch can start a new cast on the device, so one viewer connection may switch at
/// most this often. A refused switch changes nothing: the binding and its stream stay as they
/// were.
pub(crate) const SWITCH_MIN_INTERVAL: Duration = Duration::from_secs(1);
// A slot must hold one message, and raising a limit must not silently raise the worst-case memory.
const _: () = assert!(FEED_QUEUE_SLOTS >= 1);
const _: () = assert!(MAX_FEEDS * FEED_QUEUE_SLOTS * MESSAGE_CEILING_BYTES <= 64 * 1024 * 1024);
/// One pending keyframe per feed is the whole policy: a second request while one is pending is
/// coalesced onto it, because the pending keyframe already satisfies it.
pub(crate) const UPSTREAM_CONTROL_SLOTS: usize = 1;
pub(crate) const FRAMES_PATH: &str = "/ops/frames";
pub(crate) const PROTOCOL: &str = "ops.frames.v1";

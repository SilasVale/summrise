//! The audit record's channel-boundary vocabulary, split out of the parent module.
//!
//! The window/day readouts that used to live here served the console J routes (`/audit*`,
//! `/journal*`, `/denials`), which T4b retired; those readers now live at the hub entry
//! (`device/device/src/entry/audit_log/` and `entry/reads/`). What stays is the boundary vocabulary
//! the surviving channel writer and its consumers name while the console channel lives (C5d).

use serde_json::Value;

/// The tool name a channel's close writes. A boundary is not a tool call: the name is the marker
/// the page recognises, and the line's `kind` is `device`, never `mcp`.
pub(crate) const DEVICE_LEFT: &str = "device.left";

/// The tool name a channel's open writes.
pub(crate) const DEVICE_JOINED: &str = "device.joined";

/// The largest device-reported gap the console believes: 30 days.
pub(crate) const MAX_CHANNEL_GAP_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// A device's gap claim for one join generation, held only in the console process.
///
/// It is derived at read time rather than written as an audit row: the device's `Instant` is not a
/// moment on this console's clock, so persisting it would invent a fact the audit cannot prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeviceGapClaim {
    pub(crate) generation: u64,
    pub(crate) gap_ms: u64,
    pub(crate) joined_at_ms: u64,
}

/// Read a device's optional `channel_gap_ms` without ever inventing a gap.
///
/// Only a positive unsigned integer at most [`MAX_CHANNEL_GAP_MS`] is believed. A negative,
/// fractional, string, null, zero, overflowing or stale value is indistinguishable from an absent
/// field to an older device, so all of them fall through rather than becoming a duration.
pub(crate) fn parse_channel_gap_ms(value: Option<&Value>) -> Option<u64> {
    let gap = value?.as_u64()?;
    (gap > 0 && gap <= MAX_CHANNEL_GAP_MS).then_some(gap)
}

//! The audit record's channel-boundary vocabulary, split out of the parent module.
//!
//! The window/day readouts that used to live here served the console J routes (`/audit*`,
//! `/journal*`, `/denials`), which T4b retired; those readers now live at the hub entry
//! (`device/device/src/entry/audit_log/` and `entry/reads/`). S5 P4 retired the channel writer and
//! the gap/presence claims with the channel stack; what stays is the boundary vocabulary the
//! activity sentence table still names.

/// The tool name a channel's close writes. A boundary is not a tool call: the name is the marker
/// the page recognises, and the line's `kind` is `device`, never `mcp`.
pub(crate) const DEVICE_LEFT: &str = "device.left";

/// The tool name a channel's open writes.
pub(crate) const DEVICE_JOINED: &str = "device.joined";

//! The frame channel's bounds: the encoded ceiling, the OS RSS guard, the in-flight
//! rings, the poll cadences and the CDP message cap.
//!
//! Split from `ops_frames.rs` by cluster.

/// Encoded bytes on the frame channel. Decoded 1080p RGBA (~8.3 MB) and 4K (~33.2 MB) are
/// memory-only, not this ceiling (§10). Equal to the ceiling is accepted; one byte over is a gap.
#[allow(dead_code)]
pub const ENCODED_FRAME_CEILING_BYTES: usize = 2 * 1024 * 1024;
/// Hard OS memory ceiling for the whole browser tree. The guard trips *before* allocating a frame
/// that would cross it, and publishes `degraded.reason = "rss-guard"` with a gap.
#[allow(dead_code)]
pub const RSS_GUARD_BYTES: u64 = 1024 * 1024 * 1024;
/// Last-resort screenshot poll interval. Labelled "polled, not live" — never presented as live.
#[allow(dead_code)]
pub const POLL_INTERVAL_MS: u64 = 1500;
/// The pinned CfT headless-shell pack this release installs on both devices.
#[allow(dead_code)]
pub const MANAGED_PACK_VERSION: &str = "158.0.8120.0";
/// Bounded in-flight rings from §10: at most 4 decoded and 16 encoded frames at once.
#[allow(dead_code)]
pub const MAX_DECODED_IN_FLIGHT: usize = 4;
#[allow(dead_code)]
pub const MAX_ENCODED_IN_FLIGHT: usize = 16;
/// Cadence at which the cast cache is re-read. `browser.cast` returns its newest frame *immediately*
/// (`capabilities/browser.rs`), so a select loop that calls it directly never parks and pegs a
/// tokio worker per viewer. 20 ms is above the measured ~25–30 fps envelope; it is a cache-read
/// cadence, not an artificial fps cap on the CDP stream.
pub const CAST_CACHE_POLL_MS: u64 = 20;
/// One CDP JSON message bound, mirroring the browse broker's own cap.
#[allow(dead_code)]
pub(super) const CDP_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

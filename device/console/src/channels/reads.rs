//! The registry's read accessors: stored facts served back to the operator's surfaces.
//!
//! Extracted from `channels.rs` and `serve.rs` as the next cut of splitting those modules. Each
//! one takes a lock, reads one map (or counter) and answers a copy - nothing here changes state;
//! the writers stay beside the channel paths that fill them.
//!
//! The registry itself stays in [`super`].

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use crate::audit::DeviceGapClaim;

use super::{lock, ChannelRegistry, RetryNote};

impl ChannelRegistry {
    /// The deepest any outbound queue has been since the console started.
    pub(crate) fn peak_queued_frames(&self) -> usize {
        self.peak_queued.load(Ordering::Relaxed)
    }

    /// How the attempt before the last one ended, if the device has said.
    pub(crate) fn retry(&self, device_id: &str) -> Option<RetryNote> {
        lock(&self.announced.retries).get(device_id).cloned()
    }

    /// The name the device announced, if it did.
    pub(crate) fn name(&self, device_id: &str) -> Option<String> {
        lock(&self.announced.names).get(device_id).cloned()
    }

    /// The version the device announced, if it did.
    pub(crate) fn version(&self, device_id: &str) -> Option<String> {
        lock(&self.announced.versions).get(device_id).cloned()
    }

    /// Whether the device announced a capability by name.
    pub(crate) fn has_cap(&self, device_id: &str, cap: &str) -> bool {
        lock(&self.announced.caps)
            .get(device_id)
            .is_some_and(|caps| caps.iter().any(|name| name == cap))
    }

    /// When the console last saw a frame from this device, or `None` when it has seen none since it
    /// started.
    ///
    /// This is the moment `/fleet` serves as `last_frame_ms`, and the page's "seen 7m ago" reads it.
    /// A device the console never heard has no moment, so the key is omitted rather than defaulted
    /// to zero or to the time the socket opened.
    pub(crate) fn last_frame(&self, device_id: &str) -> Option<u64> {
        lock(&self.state.last_frames).get(device_id).copied()
    }

    /// The host facts the device last sent, if it has sent any.
    pub(crate) fn host(&self, device_id: &str) -> Option<serde_json::Value> {
        lock(&self.announced.hosts).get(device_id).cloned()
    }

    /// The update story the device last sent, if it has sent one.
    pub(crate) fn update(&self, device_id: &str) -> Option<serde_json::Value> {
        lock(&self.announced.updates).get(device_id).cloned()
    }

    /// The sequence a reopening subscription should ask the device for: one after the last row
    /// this console saw, or [`u64::MAX`] when it has seen none (a first connect is live-only).
    pub(super) fn events_from(&self, device_id: &str) -> u64 {
        lock(&self.state.event_seqs)
            .get(device_id)
            .map_or(u64::MAX, |seq| seq.saturating_add(1))
    }

    /// The current device claims, for a fleet read to merge with the audit's own pairs.
    pub(crate) fn device_gaps(&self) -> HashMap<String, DeviceGapClaim> {
        lock(&self.state.device_gaps).clone()
    }
}

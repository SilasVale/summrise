//! The registry's read accessors: stored facts served back to the operator's surfaces.
//!
//! Extracted from `channels.rs` and `serve.rs` as the next cut of splitting those modules. Each
//! one takes a lock, reads one map (or counter) and answers a copy - nothing here changes state;
//! the writers stay beside the channel paths that fill them.
//!
//! The registry itself stays in [`super`].

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use summrise_protocol::ServiceName;

use crate::audit::DeviceGapClaim;
use crate::workspace::WorkspaceId;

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

    /// The service names the device's live channel registered in `workspace`, sorted.
    ///
    /// Empty when the channel is not online: a socket silent past [`PRESENCE_WINDOW`] is not
    /// evidence that its services are still served, so the claim expires with the presence and the
    /// stale row is dropped here rather than kept until the socket finally closes. A device that
    /// comes back registers again.
    pub(crate) fn services(&self, workspace: &WorkspaceId, device_id: &str) -> Vec<ServiceName> {
        let online = self.online_for(workspace, device_id);
        let mut directory = lock(&self.directory);
        if !online {
            directory.remove(workspace, device_id);
            return Vec::new();
        }
        directory
            .list(workspace, device_id)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The online devices in `workspace` that registered `name`, sorted.
    ///
    /// This is A4's routing answer: a service name resolves to device ids inside one workspace and
    /// nowhere else. A row whose channel is not online is dropped first - presence is the evidence
    /// the service is still served - so a stale row can never route a call. The caller still decides
    /// which of the devices its credential may reach, and refuses an ambiguous name rather than
    /// picking one.
    pub(crate) fn route_service(&self, workspace: &WorkspaceId, name: &ServiceName) -> Vec<String> {
        let holders: Vec<String> = lock(&self.directory)
            .holders(workspace, name)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut routed = Vec::new();
        for device_id in holders {
            if self.online_for(workspace, &device_id) {
                routed.push(device_id);
            } else {
                // A half-open socket is not serving its names: forget the row, never route to it.
                lock(&self.directory).remove(workspace, &device_id);
            }
        }
        routed
    }

    /// The peer door's one lookup: `name`'s online holders in `workspace`, kept only when
    /// `admits` says this caller may reach that device.
    ///
    /// Presence is read first through [`Self::route_service`], so a half-open socket is never a
    /// candidate; the admission rule is then applied under the directory's own lock. The
    /// workspace key is the caller's console workspace, so another workspace's row is never a
    /// candidate. An unadmitted holder is `Unknown`, exactly like a name nobody serves: the door
    /// answers one bare refusal for both and never names what it did not admit.
    pub(crate) fn resolve_peer<F>(
        &self,
        workspace: &WorkspaceId,
        name: &ServiceName,
        admits: F,
    ) -> crate::directory::D2dResolution
    where
        F: Fn(&str) -> bool,
    {
        let holders = self.route_service(workspace, name);
        let online: std::collections::BTreeSet<&str> = holders.iter().map(String::as_str).collect();
        lock(&self.directory).resolve_admitted(workspace, name, |device_id| {
            online.contains(device_id) && admits(device_id)
        })
    }

    /// The peer door's named-device lookup: this one device's own row, kept only when it is
    /// online in `workspace` and `admits` says this caller may reach it.
    ///
    /// The per-device read decides first whether this device holds `name` at all; only then is
    /// presence read, with the same read-time pruning `route_service` applies: a device whose
    /// channel is not online has its row in this workspace dropped on this read and answers
    /// `Unknown` - never another holder, and no other workspace's row is touched. `admits`
    /// narrows it exactly as `resolve_peer` narrows its holders: a named device that does not
    /// hold the name, or may not be reached, is `Unknown`, indistinguishable from a name nobody
    /// serves. One named device can never be `Ambiguous`, and a name nobody registered never
    /// touches presence.
    pub(crate) fn resolve_peer_device<F>(
        &self,
        workspace: &WorkspaceId,
        device_id: &str,
        name: &ServiceName,
        admits: F,
    ) -> crate::directory::D2dResolution
    where
        F: Fn(&str) -> bool,
    {
        let holds = lock(&self.directory)
            .resolve(workspace, device_id, name)
            .is_some();
        if !holds {
            return crate::directory::D2dResolution::Unknown;
        }
        if !self.online_for(workspace, device_id) {
            // A half-open or closed socket is not serving its names: forget this workspace's
            // row, never route to it.
            lock(&self.directory).remove(workspace, device_id);
            return crate::directory::D2dResolution::Unknown;
        }
        if admits(device_id) {
            crate::directory::D2dResolution::Resolved(device_id.to_owned())
        } else {
            crate::directory::D2dResolution::Unknown
        }
    }
}

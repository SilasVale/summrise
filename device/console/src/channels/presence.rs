//! Presence: what "online" means for a device channel, and the bounded view a workspace reads.
//!
//! Extracted from `channels.rs` as cuts of splitting that module: the report interval, the
//! presence window it defines, the row/view types a presence answer is built from, and the
//! registry read that produces those views (`presence_view` and its capped helper). Every name
//! the crate uses is re-exported from the parent, so `crate::channels::…` paths are unchanged.

use std::collections::HashMap;
use std::time::Duration;

use summrise_protocol::ServiceName;

use super::{lock, ChannelRegistry};
use crate::workspace::WorkspaceId;

/// How often a connected device reports on its channel.
///
/// The device's side is `device/device/src/console.rs`: it sends one host frame every 60 s, and the
/// first tick fires as the socket opens. The console keeps its own copy of that promise instead of
/// reading a value across the wire, so a device build cannot shorten the window it is judged by.
pub(crate) const DEVICE_REPORT_INTERVAL: Duration = Duration::from_secs(60);

/// How recently a frame must have arrived for a channel to count as online.
///
/// 150 s is **2.5 × the device's 60 s report**: two missed reports fit inside it, so one slow report
/// is not an outage, while a machine that has gone to sleep behind a half-open TCP connection stops
/// claiming presence after two and a half minutes. This is the whole of `online`: a socket that
/// exists but has been silent past this window is offline.
pub(crate) const PRESENCE_WINDOW: Duration =
    Duration::from_secs(DEVICE_REPORT_INTERVAL.as_secs() * 5 / 2);

/// The most rows one [`PresenceView`] carries.
///
/// The registry itself has no cap - it holds whatever channels are live - so the view is what
/// defines the bound a page reads in one answer. A larger fleet sets `truncated` instead of
/// growing the answer without limit or dropping rows silently.
pub(crate) const MAX_PRESENCE_ROWS: usize = 1024;

/// One device's presence as its workspace reads it.
///
/// Every field is an observed fact or an honest absence: `online` is the workspace-owned channel's
/// frame inside [`PRESENCE_WINDOW`], `services` is empty unless it is online, and a moment the
/// console never saw is `None` rather than a zero or the socket's open time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceRow {
    /// The device id.
    pub(crate) id: String,
    /// Whether this workspace owns the channel and a frame arrived inside the window.
    pub(crate) online: bool,
    /// When the console last saw a frame from it; it survives the channel, because it happened.
    pub(crate) last_frame_ms: Option<u64>,
    /// When the current silence started, from the audit's boundary pair, when one is attached.
    pub(crate) last_left_ms: Option<u64>,
    /// The names its live channel registered, sorted; empty unless `online`.
    pub(crate) services: Vec<ServiceName>,
    /// The epoch the device reported applying. Filled by C4-4; `None` until a device reports one.
    #[allow(dead_code)] // Part of the v1 row shape; C4-4 writes and C4-6 reads it.
    pub(crate) epoch: Option<u64>,
    /// When that epoch was confirmed. Filled by C4-4; `None` until a device reports one.
    #[allow(dead_code)] // Part of the v1 row shape; C4-4 writes and C4-6 reads it.
    pub(crate) epoch_confirmed_at_ms: Option<u64>,
}

/// One workspace's bounded presence read: the authority's whole answer, in one shape.
///
/// The request that produces it carries no workspace and no device id - the workspace is the
/// verified caller's - so there is nothing to widen and no id to probe another workspace with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceView {
    /// The window every `online` in this view was judged by.
    #[allow(dead_code)] // Stated to the page by `/health`; kept so a row is self-describing.
    pub(crate) window_ms: u64,
    /// One row per device this workspace's channels know, sorted by id.
    pub(crate) devices: Vec<PresenceRow>,
    /// Whether more devices existed than [`MAX_PRESENCE_ROWS`], so rows were left out.
    pub(crate) truncated: bool,
}

impl PresenceView {
    /// The row for `id`, when this workspace's view carries one.
    ///
    /// A missing row is the same answer for a device that never connected, one owned by another
    /// workspace, and one cut by the bound: the view never distinguishes them.
    pub(crate) fn row(&self, id: &str) -> Option<&PresenceRow> {
        self.devices
            .binary_search_by(|row| row.id.as_str().cmp(id))
            .ok()
            .map(|index| &self.devices[index])
    }

    /// Attach the audit's open silences: the one presence-adjacent fact the channel registry does
    /// not keep in memory, read from the same fleet window the fleet answer already loads.
    pub(crate) fn with_last_lefts(mut self, last_lefts: &HashMap<String, u64>) -> Self {
        for row in &mut self.devices {
            row.last_left_ms = last_lefts.get(&row.id).copied();
        }
        self
    }
}

impl ChannelRegistry {
    /// One workspace's presence view: the fleet-wide read of the presence authority.
    ///
    /// Only channels this workspace owns are read, so a device of another workspace is absent
    /// exactly like one that does not exist - never a row marked offline, which would confirm it
    /// exists somewhere. A row's services are its online registration and nothing else: an offline
    /// channel's directory row is dropped here, the same read-time rule [`Self::services`] and
    /// [`Self::route_service`] apply. The answer is bounded by [`MAX_PRESENCE_ROWS`]; a larger
    /// fleet says so with `truncated` rather than growing or silently dropping rows.
    pub(crate) fn presence_view(&self, workspace: &WorkspaceId) -> PresenceView {
        self.presence_view_capped(workspace, MAX_PRESENCE_ROWS)
    }

    /// [`Self::presence_view`] with the row bound injected, so a test proves the cut without
    /// building a thousand channels.
    ///
    /// `pub(super)` because its only callers are the presence tests beside the registry in
    /// `channels::tests`, outside this module.
    pub(super) fn presence_view_capped(&self, workspace: &WorkspaceId, cap: usize) -> PresenceView {
        let window_ms = PRESENCE_WINDOW.as_millis() as u64;
        // The owner map is the registry's device set: it is written at connect from the verified
        // registry row and never from a frame. Sorted so the answer (and the cut) is deterministic.
        let mut ids: Vec<String> = lock(&self.state.owners)
            .iter()
            .filter(|(_, owner)| *owner == workspace)
            .map(|(device_id, _)| device_id.clone())
            .collect();
        ids.sort();
        let truncated = ids.len() > cap;
        ids.truncate(cap);

        let mut devices = Vec::with_capacity(ids.len());
        for device_id in ids {
            // Re-read the owner: a reconnect may have moved the id to another workspace since the
            // candidate list was taken, and then this workspace does not own its channel - so the
            // id is left out of the answer entirely, never listed as this workspace's offline row.
            if lock(&self.state.owners).get(&device_id) != Some(workspace) {
                continue;
            }
            // The same authority [`Self::online_for`] is: the owner re-read above already left
            // only this workspace's ids, and presence is the frame window on the live channel.
            let online = self.online_for(workspace, &device_id);
            // The one services read: online it is the registration, offline the stale row expires
            // here. The id is already this workspace's, so the read cannot cross a workspace.
            let services = self.services(workspace, &device_id);
            devices.push(PresenceRow {
                last_frame_ms: lock(&self.state.last_frames).get(&device_id).copied(),
                last_left_ms: None,
                id: device_id,
                online,
                services,
                epoch: None,
                epoch_confirmed_at_ms: None,
            });
        }
        PresenceView {
            window_ms,
            devices,
            truncated,
        }
    }
}

impl ChannelRegistry {
    /// Whether a frame arrived on the live channel within [`PRESENCE_WINDOW`].
    ///
    /// **A SOCKET IS A CONNECTION, NOT PRESENCE.** The console used to answer this by asking whether
    /// a channel existed, so a half-open TCP connection to a sleeping machine kept claiming it was
    /// there (measured on DESKTOP-14RJCR8, offline on the tailnet for 7+ minutes while `/fleet`
    /// served `"online": true`). The device reports every [`DEVICE_REPORT_INTERVAL`], so a channel
    /// that has sent nothing for 2.5 reports is offline even though its socket still exists.
    pub(super) fn online(&self, device_id: &str) -> bool {
        let now = (self.now)();
        let window_ms = PRESENCE_WINDOW.as_millis() as u64;
        lock(&self.state.live)
            .get(device_id)
            .is_some_and(|channel| {
                channel
                    .last_frame_ms
                    .is_some_and(|at| now.saturating_sub(at) <= window_ms)
            })
    }

    /// Whether the channel owned by `workspace` sent a frame within [`PRESENCE_WINDOW`].
    ///
    /// Presence is one fact per (workspace, device): a channel's owner is recorded at connect from
    /// the device registry row, never from a frame, so a workspace that does not own the channel
    /// reads it exactly like an unknown device. A channel with no recorded owner is the legacy
    /// in-memory case and is adopted into this store's own namespace, the rule [`Self::open`] uses.
    pub(crate) fn online_for(&self, workspace: &WorkspaceId, device_id: &str) -> bool {
        let owner = *lock(&self.state.owners)
            .entry(device_id.to_owned())
            .or_insert(self.local);
        owner == *workspace && self.online(device_id)
    }
}

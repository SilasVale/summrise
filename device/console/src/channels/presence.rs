//! Presence: what "online" means for a device channel, and the bounded view a workspace reads.
//!
//! Extracted from `channels.rs` as the first cut of splitting that module: the report interval,
//! the presence window it defines, and the row/view types a presence answer is built from. The
//! registry in the parent module still produces these views (`presence_view` and its capped
//! helper); moving that production is a later cut at the same seam. Every name here is
//! re-exported from the parent, so `crate::channels::…` paths are unchanged.

use std::collections::HashMap;
use std::time::Duration;

use summrise_protocol::ServiceName;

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

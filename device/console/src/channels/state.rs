//! The per-device state blocks the registry composes.
//!
//! `Live` is one socket's row; `ChannelState` is everything keyed by device that lives and dies
//! with channels; `Announced` is the last-known facts a device volunteered, kept after its socket
//! closes. The registry's own fields (clock, bounds, doors) stay in [`super`], as do the writers
//! and readers of these blocks; this module owns only the shapes.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::mpsc;

use crate::audit::DeviceGapClaim;
use crate::workspace::WorkspaceId;

use super::types::{Outbound, Pending};

/// One live channel, as the registry sees it.
pub(super) struct Live {
    pub(super) generation: u64,
    /// The console clock at the join this socket opened: the return half of a device-reported gap.
    pub(super) joined_at_ms: u64,
    pub(super) outbound: mpsc::Sender<Outbound>,
    pub(super) pending: Pending,
    /// When a frame last arrived on THIS socket, or `None` until one does.
    ///
    /// The clock belongs to the channel, not the device: a replacement starts empty, because the
    /// old socket's last frame is not evidence that the new one is alive.
    pub(super) last_frame_ms: Option<u64>,
}

/// Milliseconds since the Unix epoch, for a registry with no console clock of its own.
pub(super) fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// This process's prefix for the `trace.call` values it mints: eight random bytes as hex.
///
/// Randomness, not a pid or a clock: a console that restarts must not mint a trace an earlier
/// process already used, or the device journal would show two different calls under one id.
pub(super) fn mint_trace_prefix() -> String {
    use rand_core::{OsRng, RngCore};

    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    let mut text = String::with_capacity(20);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    format!("console-{text}")
}

/// How the attempt before a device's current one ended, as that device reported it on connecting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryNote {
    /// How many attempts had failed before the one that carried this note.
    pub attempts: u8,
    /// The failure in a sentence, or empty when the device sent none.
    pub reason: String,
}

/// What each device announced on its channel, one map per section of the frame.
///
/// Grouped so the registry's own state stays the channels and their ledgers, and these per-device
/// facts are read and written as one block. A map outlives its channel: "last known" is what an
/// operator reads for a device that is down.
pub(super) struct Announced {
    /// The version each device announced when it opened its channel, for the operator's device list.
    pub(super) versions: Mutex<HashMap<String, String>>,
    /// The machine name each device announced, for an operator list that reads like a list of machines.
    pub(super) names: Mutex<HashMap<String, String>>,
    /// The last host facts each device sent over its channel: the machine, its sessions, and where
    /// the per-user helper landed. Kept after a channel closes, because "last known" is what an
    /// operator needs to read a device that is down.
    pub(super) hosts: Mutex<HashMap<String, serde_json::Value>>,
    /// The last update story each device sent, as the device wrote it: the version it runs, its last
    /// start's verdict and the updater's last answer. A separate map from `hosts` because it is a
    /// separate section of the frame, and the console carries it through unchanged; a device that
    /// has never sent one has no entry, which is what lets the page draw nothing new for it.
    pub(super) updates: Mutex<HashMap<String, serde_json::Value>>,
    /// How the attempt before the current channel ended, per device. It arrives ON the next connect:
    /// a device cannot report a failure over the connection that failed, so the story is one attempt
    /// behind, and the label in the page says so.
    pub(super) retries: Mutex<HashMap<String, RetryNote>>,
    /// The capability list each device announced. The console offers a terminal stream only to a
    /// device that names `terminal.stream`; an older build would fail to parse the frame and say
    /// nothing, which is a hung stream rather than a fallback.
    pub(super) caps: Mutex<HashMap<String, Vec<String>>>,
    /// The control-state version each device advertised in its status frame. A device that never
    /// advertised it gets no control frame: an old build must never see an unknown frame.
    pub(super) control_features: Mutex<HashMap<String, u32>>,
    /// The revocation version each device advertised; absent is an old device.
    pub(super) revocation_features: Mutex<HashMap<String, u32>>,
}

/// The per-device channel state: who is live, what was last seen, and what each channel holds.
///
/// Grouped so the registry's own fields are its clock, its bounds and its doors, while everything
/// that lives and dies with a device's socket is one block. Every map is keyed by device id except
/// `streams`, keyed by the frame id that opened the subscription.
pub(super) struct ChannelState {
    pub(super) live: Mutex<HashMap<String, Live>>,
    /// The moment the console last saw any frame from each device, since it started.
    ///
    /// This outlives a channel: closing the socket must not erase when the device was last heard.
    /// It is a record, not a presence claim — [`online`](Self::online) asks the live channel, so a
    /// reopened channel that has sent nothing still reads offline even while this moment is recent.
    pub(super) last_frames: Mutex<HashMap<String, u64>>,
    /// Which workspace owns each device's channel. A follow is served only to that workspace.
    /// Owners are in-process facts, never put on a frame, in an error, or on disk.
    pub(super) owners: Mutex<HashMap<String, WorkspaceId>>,
    /// The live terminal subscriptions, by the frame id that opened each one. A `term` frame on the
    /// channel is delivered here and never mistaken for an answer.
    pub(super) streams: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    /// The last device journal sequence seen per device, so a reconnect asks for the row after it
    /// rather than starting live-only. This outlives a channel: the socket closing is not the
    /// device's journal ending.
    pub(super) event_seqs: Mutex<HashMap<String, u64>>,
    /// Device-reported gaps claimed on this process's current join generation, per device.
    ///
    /// Process-local and derived at read time: a claim is not an audit row, so a console restart
    /// withholds the duration rather than inventing one from another clock.
    pub(super) device_gaps: Mutex<HashMap<String, DeviceGapClaim>>,
}

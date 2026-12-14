//! Construction of the channel registry: the one place that wires every field.
//!
//! [`ChannelRegistry::new`] and its two injected-bound variants build the registry from the
//! per-device state blocks ([`super::state`]), the C4 delivery ledgers ([`super::control`]) and the
//! channel's own bounds ([`super::types`]). The shape itself stays in [`super`], and the paths that
//! use it live in the sibling modules.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::Notify;

use crate::directory::ServiceDirectory;
use crate::workspace::WorkspaceId;

use super::control::{ControlDelivery, RevocationDelivery};
use super::state::{mint_trace_prefix, system_now_ms, Announced, ChannelState};
use super::{ChannelRegistry, REPLY_TIMEOUT, SEND_TIMEOUT};

impl ChannelRegistry {
    pub(crate) fn new() -> Self {
        Self::with_send_timeout(SEND_TIMEOUT)
    }

    /// The registry with an injected send bound, so a test can observe a wedged socket without
    /// waiting five seconds.
    pub(crate) fn with_send_timeout(send_timeout: Duration) -> Self {
        Self::with_timeouts(send_timeout, REPLY_TIMEOUT)
    }

    /// The registry with both bounds injected: the socket's accept and the device's answer.
    pub(crate) fn with_timeouts(send_timeout: Duration, reply_timeout: Duration) -> Self {
        Self {
            next_request: AtomicU64::new(0),
            next_generation: AtomicU64::new(0),
            state: ChannelState {
                live: Mutex::new(HashMap::new()),
                last_frames: Mutex::new(HashMap::new()),
                owners: Mutex::new(HashMap::new()),
                streams: Mutex::new(HashMap::new()),
                event_seqs: Mutex::new(HashMap::new()),
                device_gaps: Mutex::new(HashMap::new()),
            },
            in_flight: Mutex::new(HashMap::new()),
            peak_queued: AtomicUsize::new(0),
            announced: Announced {
                versions: Mutex::new(HashMap::new()),
                names: Mutex::new(HashMap::new()),
                hosts: Mutex::new(HashMap::new()),
                updates: Mutex::new(HashMap::new()),
                retries: Mutex::new(HashMap::new()),
                caps: Mutex::new(HashMap::new()),
                control_features: Mutex::new(HashMap::new()),
                revocation_features: Mutex::new(HashMap::new()),
            },
            control: Mutex::new(ControlDelivery::default()),
            revocation: Mutex::new(RevocationDelivery::default()),
            audit: None,
            now: std::sync::Arc::new(system_now_ms),
            changed: Notify::new(),
            send_timeout,
            reply_timeout,
            trace_prefix: mint_trace_prefix(),
            next_trace: AtomicU64::new(0),
            minted_traces: Mutex::new(VecDeque::new()),
            directory: Mutex::new(ServiceDirectory::new()),
            local: WorkspaceId::mint(),
            entry: Mutex::new(None),
            entry_stream: Mutex::new(None),
            entry_stream_up: Mutex::new(None),
        }
    }
}

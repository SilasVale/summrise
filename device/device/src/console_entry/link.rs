//! The console link: one socket's writer and the correlated tables under one cap.
//!
//! Every entry call and stream on a live console socket shares these tables, so the cap is judged
//! over both kinds under one lock (the shared-cap ruling). The process link is installed by the
//! serve loop as its socket opens and replaced when it reconnects.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use summrise_protocol::{EntryCall, EntryReply, EntryStreamFrame};

use super::stream::{StreamFail, STREAM_CHANNEL_SLOTS};
use crate::console::Outbound;
use crate::entry::upstream::{ControlPlane, UpstreamError, UpstreamFuture};

/// The most entry calls in flight at once.
pub(crate) const MAX_IN_FLIGHT: usize = 16;

/// How long one entry call waits for the console's answer.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// One registered waiter, with the operation it asked for.
///
/// The operation travels with the registration so [`deliver_reply`] can apply the reply cap that
/// belongs to the call the correlation id names (per-op gate: bootstrap 64KiB, http reply 8MiB) -
/// the cap is decided from the registered op, never guessed from a reply length.
pub(super) struct PendingWaiter {
    pub(super) op: String,
    pub(super) sender: tokio::sync::oneshot::Sender<EntryReply>,
}

/// One open stream's delivery half: the sender its source reads, and the last accepted `seq`.
pub(super) struct StreamEntry {
    pub(super) tx: tokio::sync::mpsc::Sender<Result<EntryStreamFrame, StreamFail>>,
    pub(super) last_seq: Option<u64>,
}

/// The entry's correlated tables.
///
/// One lock over both is the shared-cap ruling (④): a call and a stream are judged against
/// [`MAX_IN_FLIGHT`] together, so neither kind can slip past the cap while the other counts.
pub(super) struct LinkTables {
    pub(super) pending: HashMap<u64, PendingWaiter>,
    pub(super) streams: HashMap<u64, StreamEntry>,
}

pub(super) type Tables = Arc<Mutex<LinkTables>>;

/// The write half and the in-flight map of one live console socket.
#[derive(Clone)]
pub(crate) struct EntryLink {
    /// The socket's one writer: the serve loop drains this channel onto the wire.
    pub(super) outbound: tokio::sync::mpsc::Sender<Outbound>,
    /// Both correlated tables (one-shot waiters and open streams) under their shared cap.
    pub(super) pending: Tables,
    next_id: Arc<AtomicU64>,
}

/// The process's current link, replaced whenever a socket opens.
static LINK: OnceLock<Mutex<Option<EntryLink>>> = OnceLock::new();

pub(super) fn cell() -> MutexGuard<'static, Option<EntryLink>> {
    LINK.get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl EntryLink {
    /// A link over one socket's writer.
    pub(crate) fn new(outbound: tokio::sync::mpsc::Sender<Outbound>) -> Self {
        Self {
            outbound,
            pending: Arc::new(Mutex::new(LinkTables {
                pending: HashMap::new(),
                streams: HashMap::new(),
            })),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Register one waiter if the in-flight cap still has room, checking the bound and
    /// inserting under the same lock so a concurrent burst can never admit more than
    /// [`MAX_IN_FLIGHT`] waiters however threads interleave.
    pub(super) fn try_insert(
        &self,
        id: u64,
        op: String,
        sender: tokio::sync::oneshot::Sender<EntryReply>,
    ) -> bool {
        let mut tables = self.pending.lock().expect("the entry tables");
        if tables.pending.len() + tables.streams.len() >= MAX_IN_FLIGHT {
            return false;
        }
        tables.pending.insert(id, PendingWaiter { op, sender });
        true
    }

    /// Register one open stream under the same shared cap and the same lock as [`Self::try_insert`].
    pub(super) fn try_insert_stream(
        &self,
        id: u64,
        tx: tokio::sync::mpsc::Sender<Result<EntryStreamFrame, StreamFail>>,
    ) -> bool {
        let mut tables = self.pending.lock().expect("the entry tables");
        if tables.pending.len() + tables.streams.len() >= MAX_IN_FLIGHT {
            return false;
        }
        tables
            .streams
            .insert(id, StreamEntry { tx, last_seq: None });
        true
    }

    /// Forget one stream: drop its sender, so its source drains what is queued and then fails.
    ///
    /// The registry itself deregisters inline under its lock; the handler's cleanup entry is the
    /// free [`stream_forget`] (N5), which resolves the process link for it.
    pub(super) fn forget_stream(&self, id: u64) {
        self.pending
            .lock()
            .expect("the entry tables")
            .streams
            .remove(&id);
    }

    /// Open one stream over this link: allocate its id, register it, and write the N1 call.
    ///
    /// No acknowledgement is awaited (GU-N3-1): the write is the open, and a first-frame timeout
    /// is the relay's idle bound, never [`REPLY_TIMEOUT`].
    // The id-less form is the N3 contract's (`l433` §1.2.3) and the tests' entry; the production
    // seam uses [`Self::open_stream_registered`] so the source can deregister on drop.
    #[allow(dead_code)]
    pub(super) async fn open_stream(
        &self,
        call: EntryCall,
    ) -> Result<tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>, UpstreamError>
    {
        self.open_stream_registered(call).await.map(|(_, rx)| rx)
    }

    /// [`Self::open_stream`] keeping the allocated id, so the production source can deregister
    /// itself when it is dropped.
    pub(super) async fn open_stream_registered(
        &self,
        call: EntryCall,
    ) -> Result<
        (
            u64,
            tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
        ),
        UpstreamError,
    > {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        if !self.try_insert_stream(id, tx) {
            return Err(UpstreamError::Unavailable);
        }
        let frame = summrise_protocol::Frame::entry(id, call);
        let value = match serde_json::to_value(frame) {
            Ok(value) => value,
            Err(_) => {
                self.forget_stream(id);
                return Err(UpstreamError::Malformed);
            }
        };
        if self.outbound.send(Outbound::Answer(value)).await.is_err() {
            self.forget_stream(id);
            return Err(UpstreamError::Unavailable);
        }
        Ok((id, rx))
    }

    /// Ask the control plane one question and wait for its correlated answer.
    pub(super) async fn call(&self, call: EntryCall) -> Result<EntryReply, UpstreamError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, answer) = tokio::sync::oneshot::channel();
        if !self.try_insert(id, call.op.clone(), sender) {
            return Err(UpstreamError::Unavailable);
        }
        let frame = summrise_protocol::Frame::entry(id, call);
        let value = serde_json::to_value(frame).map_err(|_| UpstreamError::Malformed)?;
        if self.outbound.send(Outbound::Answer(value)).await.is_err() {
            self.pending
                .lock()
                .expect("the entry tables")
                .pending
                .remove(&id);
            return Err(UpstreamError::Unavailable);
        }
        match tokio::time::timeout(REPLY_TIMEOUT, answer).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(UpstreamError::Unavailable),
            Err(_) => {
                self.pending
                    .lock()
                    .expect("the entry tables")
                    .pending
                    .remove(&id);
                Err(UpstreamError::Timeout)
            }
        }
    }
}

/// Make `link` the process's current console link (the serve loop calls this as its socket opens).
pub(crate) fn install(link: EntryLink) {
    *cell() = Some(link);
}

/// One entry call over the current link, or [`UpstreamError::Unavailable`] without one.
pub(crate) async fn entry_call(call: EntryCall) -> Result<EntryReply, UpstreamError> {
    let link = cell().clone().ok_or(UpstreamError::Unavailable)?;
    link.call(call).await
}

/// The production control plane: the device's one console link.
pub(crate) struct LinkedControlPlane;

impl ControlPlane for LinkedControlPlane {
    fn call<'a>(
        &'a self,
        call: EntryCall,
    ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
        Box::pin(async move { entry_call(call).await })
    }
}

//! The stream half of the entry door: opening, writing up, and routing downstream frames.
//!
//! A stream is one long-lived correlated read beside the one-shot calls; it lives in the same
//! tables and under the same cap as they do, and a terminal or malformed frame deregisters it in
//! the same lock that delivers it.

use std::sync::Arc;

use summrise_protocol::{EntryCall, EntryStreamFrame, EntryStreamUp, StreamKind};

use super::link::{cell, EntryLink, Tables};
use crate::console::Outbound;
use crate::entry::upstream::{ConsoleStreamSource, UpstreamError};

/// How many frames one stream's delivery channel holds before the stream is deregistered.
///
/// The channel is bounded and delivery is a `try_send`: a full one deregisters the stream and
/// closes its sender, so the serve loop never waits on a slow consumer (GU-N3-3).
pub(crate) const STREAM_CHANNEL_SLOTS: usize = 64;

/// Why a stream's delivery channel closed with no terminal frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamFail {
    /// The registry deregistered the stream or the link went away: no terminal frame follows.
    Closed,
}

/// Open one stream over the current link, or [`UpstreamError::Unavailable`] without one.
///
/// The [`EntryCall`] is assembled by the caller (N5/N6/N8), which fills the N1 `cursor` member
/// from [`crate::entry::stream::upstream_cursor`]; this seam forwards the body verbatim and
/// invents no cursor.
#[allow(dead_code)]
pub(crate) async fn stream_open(call: EntryCall) -> Result<ConsoleStreamSource, UpstreamError> {
    let link = cell().clone();
    stream_open_over(link.as_ref(), call).await
}

/// The body of [`stream_open`] over a named link (or none), shared with its tests so neither
/// keeps a second copy of the route extraction or the deregistration wiring.
pub(super) async fn stream_open_over(
    link: Option<&EntryLink>,
    call: EntryCall,
) -> Result<ConsoleStreamSource, UpstreamError> {
    let Some(link) = link else {
        return Err(UpstreamError::Unavailable);
    };
    let route = call
        .body
        .get("route")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let (id, rx) = link.open_stream_registered(call).await?;
    let up = StreamUp {
        id,
        outbound: link.outbound.clone(),
        tables: Arc::clone(&link.pending),
    };
    let tables = Arc::clone(&link.pending);
    Ok(ConsoleStreamSource::with_cleanup(route, rx, move || {
        tables
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .streams
            .remove(&id);
    })
    .with_up(up))
}

/// Forget one open stream by id over the process's current link; with no link there is nothing
/// to forget.
#[allow(dead_code)]
pub(crate) fn stream_forget(id: u64) {
    if let Some(link) = cell().clone() {
        link.forget_stream(id);
    }
}

/// The uplink write half of one open stream: the same frame id the downstream source reads, and
/// the link's one writer.
///
/// It is [`Clone`] and carries no id the caller can choose: every frame it writes names the id the
/// open allocated, so one stream can never write into another's id space and there is no second
/// id space to keep in step. A write is refused once the stream is deregistered (a terminal
/// downstream frame, [`stream_forget`], or the source's drop) or the console socket closes - never
/// a silent success into a dead stream.
#[derive(Clone)]
// The N7 frames handler is the production caller; this lane only tests the seam.
#[allow(dead_code)]
pub(crate) struct StreamUp {
    /// The id the open allocated, shared with the downstream source.
    id: u64,
    /// The link's one writer; the serve loop drains it onto the socket.
    outbound: tokio::sync::mpsc::Sender<Outbound>,
    /// The registry this stream lives in, so a write can tell a closed stream from a live one.
    tables: Tables,
}

impl StreamUp {
    /// The frame id shared with the downstream source.
    // The N7 frames handler reads it for its records; this lane only tests it.
    #[allow(dead_code)]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Write one upstream frame over the link's writer.
    ///
    /// The N1 shape judges itself (version and serialized cap) before anything is written; a
    /// stream no longer registered, or a socket that closed, is [`UpstreamError::Unavailable`].
    // The N7 frames handler is the production caller; this lane only tests the seam.
    #[allow(dead_code)]
    pub(crate) async fn write(&self, up: EntryStreamUp) -> Result<(), UpstreamError> {
        up.validate().map_err(|_| UpstreamError::Malformed)?;
        let live = self
            .tables
            .lock()
            .expect("the entry tables")
            .streams
            .contains_key(&self.id);
        if !live {
            return Err(UpstreamError::Unavailable);
        }
        let value = up_frame_value(self.id, up).ok_or(UpstreamError::Malformed)?;
        self.outbound
            .send(Outbound::Answer(value))
            .await
            .map_err(|_| UpstreamError::Unavailable)
    }
}

/// The wire value of one upstream frame: `{"id": N, "entry_stream_up": {...}}`.
///
/// Built through the N1 [`summrise_protocol::Frame`] shape - never by hand - so the member names
/// and their omission stay the protocol's, not this seam's.
#[allow(dead_code)]
pub(super) fn up_frame_value(id: u64, up: EntryStreamUp) -> Option<serde_json::Value> {
    let frame = summrise_protocol::Frame {
        id,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: None,
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: Some(up),
        subkey: None,
    };
    serde_json::to_value(frame).ok()
}

/// Route one inbound text as an entry stream frame; `true` when it carried the stream member.
///
/// Like [`deliver_reply`], a frame for an id nobody registered is consumed and dropped: a stale
/// or hostile frame must never open a stream or reach another one.
pub(crate) fn deliver_stream(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let link = cell().clone();
    route_stream(link.as_ref(), &value)
}

/// The routing body of [`deliver_stream`], with the link named so a test needs no process link.
///
/// The decision is made and applied under the table lock: a terminal frame is delivered and its
/// id deregistered in one step, so a late frame for the same id can never find it again. `seq` is
/// enforced here (the registry layer): the first frame is 0 and each next is exactly one more;
/// a skipped, repeated or backward sequence is refused as an error terminal, never delivered.
pub(super) fn route_stream(link: Option<&EntryLink>, value: &serde_json::Value) -> bool {
    let Some(frame_value) = value.get("entry_stream") else {
        return false;
    };
    let Some(id) = value.get("id").and_then(serde_json::Value::as_u64) else {
        return true;
    };
    let Some(link) = link else {
        return true;
    };
    let mut tables = link.pending.lock().expect("the entry tables");
    let Some(entry) = tables.streams.get_mut(&id) else {
        return true;
    };
    let tx = entry.tx.clone();
    let accepted = match serde_json::from_value::<EntryStreamFrame>(frame_value.clone()) {
        Ok(frame) if frame.validate().is_ok() => {
            if entry.last_seq.map_or(0, |seq| seq + 1) == frame.seq {
                entry.last_seq = Some(frame.seq);
                Some(frame)
            } else {
                None
            }
        }
        _ => None,
    };
    match accepted {
        Some(frame) => {
            let terminal = !matches!(frame.kind, StreamKind::Chunk);
            if tx.try_send(Ok(frame)).is_err() || terminal {
                tables.streams.remove(&id);
            }
        }
        None => {
            let _ = tx.try_send(Err(StreamFail::Closed));
            tables.streams.remove(&id);
        }
    }
    true
}

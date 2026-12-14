//! The subscription path on a device channel: follow a terminal stream, then stop it.
//!
//! A subscription forwards a `terminal.read` and keeps receiving pushed `term` frames until the
//! caller drops the receiver; [`ChannelRegistry::unsubscribe`] then drops the sink and tells the
//! device to stop following. The waiter-slot claim is shared with the request path and stays in
//! [`super::request::wait_for_channel`]; the socket and the serve loop stay in [`super`].

use std::sync::atomic::Ordering;

use serde_json::Value;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};

use crate::workspace::{WorkspaceId, WS_STREAM_DENIED};

use super::guards::{InFlight, PendingGuard, StreamSubscription};
use super::{
    lock, ChannelRegistry, Outbound, Reply, RequestAuth, RequestError, StreamDenied,
    CHANNEL_CAPACITY,
};

impl ChannelRegistry {
    /// Open a terminal subscription on a device's channel for the local workspace.
    ///
    /// The legacy wrapper supplies this store's own namespace on both open and subscribe, so its
    /// path is byte-for-byte the old one until Task 8 serves foreign callers through
    /// [`Self::subscribe_for`].
    #[allow(dead_code)] // legacy local-namespace stream wrapper
    pub(crate) async fn subscribe(
        &self,
        device_id: &str,
        session_id: &str,
        from: u64,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
    ) -> Result<(u64, mpsc::Receiver<Value>, Reply), RequestError> {
        self.subscribe_for(device_id, session_id, from, mcp, auth, trace, &self.local)
            .await
            .map_err(|denied| match denied {
                // Unreachable: the legacy open path records this store's local owner, so the guard
                // cannot deny the local wrapper. Task 8 maps the workspace arm to WS_STREAM_DENIED.
                StreamDenied::WorkspaceDenied(_) => RequestError::Offline,
                StreamDenied::Request(error) => error,
            })
    }

    /// Open a terminal subscription on a device's channel for `workspace`.
    ///
    /// The frame carries a `terminal.read` as its request: that is what the device authorizes, what
    /// it executes once (the ack is the first read), and what its audit records. What follows is
    /// pushed — `{"term": {...}}` frames with no request id — until the caller drops the receiver
    /// and [`ChannelRegistry::unsubscribe`] stops it.
    ///
    /// The owner check is the first thing this method does, **before** a request id is taken, a
    /// sink is inserted, or a frame is queued: a workspace that does not own the device gets only
    /// the denial code, no frame bytes on the socket and no state left behind. No owner id enters
    /// the error, the frame, or a log.
    // The arity is `subscribe`'s existing six arguments plus the caller's workspace; bundling
    // them would churn every current caller and Task 8's wire-up for no behavior change.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn subscribe_for(
        &self,
        device_id: &str,
        session_id: &str,
        from: u64,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
        workspace: &WorkspaceId,
    ) -> Result<(u64, mpsc::Receiver<Value>, Reply), StreamDenied> {
        {
            let mut owners = lock(&self.state.owners);
            if let Some(owner) = owners.get(device_id) {
                if *owner != *workspace {
                    return Err(StreamDenied::WorkspaceDenied(WS_STREAM_DENIED));
                }
            } else {
                // A channel with no recorded owner is the legacy in-memory case: adopt it into the
                // caller's workspace once, the same rule a persisted registry applies at load.
                owners.insert(device_id.to_owned(), *workspace);
            }
        }
        let _in_flight = InFlight::begin(self, device_id).map_err(StreamDenied::Request)?;
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (outbound, pending, receiver) = self
            .wait_for_channel(device_id, id)
            .await
            .ok_or(StreamDenied::Request(RequestError::Offline))?;
        // The sink exists before the frame is sent: a device may push before the ack is read.
        let (sink, stream) = mpsc::channel::<Value>(CHANNEL_CAPACITY);
        lock(&self.state.streams).insert(id, sink);
        let guard = StreamSubscription {
            streams: &self.state.streams,
            id,
            armed: true,
        };
        let _pending = PendingGuard {
            pending: pending.clone(),
            id,
        };
        let (accepted, accepted_rx) = oneshot::channel();
        let mut frame = summrise_protocol::Frame::follow(id, mcp, session_id.to_owned(), from);
        frame.trace = Some(trace.to_owned());
        auth.attach(&mut frame);
        let frame = serde_json::to_string(&frame).expect("the frame serializes");
        match outbound.try_send(Outbound::Text {
            id,
            frame,
            accepted,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Err(StreamDenied::Request(RequestError::Busy)),
            Err(TrySendError::Closed(_)) => {
                return Err(StreamDenied::Request(RequestError::Offline))
            }
        }
        match tokio::time::timeout(self.send_timeout, accepted_rx).await {
            Err(_) => return Err(StreamDenied::Request(RequestError::SendTimeout)),
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => return Err(StreamDenied::Request(error)),
            Ok(Err(_)) => return Err(StreamDenied::Request(RequestError::Disconnected)),
        }
        match tokio::time::timeout(self.reply_timeout, receiver).await {
            Err(_) => Err(StreamDenied::Request(RequestError::ReplyTimeout)),
            Ok(Ok(answer)) => answer
                .map(|answered| {
                    guard.disarm();
                    (id, stream, answered.reply)
                })
                .map_err(StreamDenied::Request),
            Ok(Err(_)) => Err(StreamDenied::Request(RequestError::Disconnected)),
        }
    }

    /// Stop a terminal subscription: drop its sink and tell the device to stop following.
    ///
    /// It is deliberately not awaited: a closed tab must not wait on a device, and the frames that
    /// race the unsubscribe find no sink and are dropped.
    pub(crate) fn unsubscribe(&self, device_id: &str, sub: u64) {
        lock(&self.state.streams).remove(&sub);
        let outbound = lock(&self.state.live)
            .get(device_id)
            .map(|live| live.outbound.clone());
        let Some(outbound) = outbound else {
            return;
        };
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let frame = serde_json::to_string(&summrise_protocol::Frame::unsubscribe(id, sub))
            .expect("the frame serializes");
        let (accepted, _dropped) = oneshot::channel();
        let _ = outbound.try_send(Outbound::Text {
            id,
            frame,
            accepted,
        });
    }
}

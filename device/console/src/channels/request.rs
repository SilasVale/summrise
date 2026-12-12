//! The request and subscription paths on a device channel.
//!
//! A request forwards one MCP call with its grant and waits for the device's answer; a
//! subscription follows a terminal stream until the caller drops it. Both share one waiter-slot
//! rule: the waiter is registered on the live channel while the registry holds it, so a
//! replacement can neither inherit a waiter nor lose one. `wait_for_channel` is that shared claim.
//!
//! The socket and the serve loop stay in [`super`]; this module owns only what a caller's
//! request does on the way to the device.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};

use crate::workspace::{WorkspaceId, WS_STREAM_DENIED};

use super::guards::{InFlight, PendingGuard, StreamSubscription};
use super::{
    lock, Answer, Answered, ChannelRegistry, Outbound, Pending, Reply, RequestAuth, RequestError,
    StreamDenied, CHANNEL_CAPACITY, RECONNECT_WAIT,
};

impl ChannelRegistry {
    /// Forward `mcp` and the grant that authorizes it, then wait for the device's own answer.
    ///
    /// The request waits up to [`RECONNECT_WAIT`] for a live channel. Once it is written, it is bound
    /// to the channel that carried it: a replacement does not inherit the pending request, which
    /// therefore fails as [`RequestError::Disconnected`] and is not retried by the console.
    pub(crate) async fn request(
        &self,
        device_id: &str,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
    ) -> Result<Reply, RequestError> {
        self.request_within_acknowledged(device_id, mcp, auth, trace, self.reply_timeout)
            .await
            .map(|answered| answered.reply)
    }

    /// Forward an exchange and keep the machine position the answer names.
    ///
    /// The proxied path is the one caller that needs it: its audit line records the same call, and
    /// the position is what lets a reader fetch the machine's own row later.
    pub(crate) async fn request_acknowledged(
        &self,
        device_id: &str,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
    ) -> Result<Answered, RequestError> {
        self.request_within_acknowledged(device_id, mcp, auth, trace, self.reply_timeout)
            .await
    }

    /// Forward `mcp` and wait `reply` for the device's answer.
    ///
    /// [`request`](Self::request) uses [`REPLY_TIMEOUT`], which is right for a tool that answers in
    /// milliseconds. `runs.exec` is the exception: it blocks on the device for the command's own
    /// timeout, so the proxy passes the run's wait here — otherwise the console would answer 504 while
    /// the command kept running and its history row was still written.
    /// Forward an exchange, wait `reply` for an answer, and keep the machine's position for it.
    pub(crate) async fn request_within_acknowledged(
        &self,
        device_id: &str,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
        reply: Duration,
    ) -> Result<Answered, RequestError> {
        let _in_flight = InFlight::begin(self, device_id)?;
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (outbound, pending, receiver) = self
            .wait_for_channel(device_id, id)
            .await
            .ok_or(RequestError::Offline)?;

        let _guard = PendingGuard {
            pending: pending.clone(),
            id,
        };

        let (accepted, accepted_rx) = oneshot::channel();
        let mut frame = summrise_protocol::Frame::call(id, mcp);
        frame.trace = Some(trace.to_owned());
        auth.attach(&mut frame);
        let frame = serde_json::to_string(&frame).expect("the frame serializes");
        let queued = outbound.max_capacity().saturating_sub(outbound.capacity());
        match outbound.try_send(Outbound::Text {
            id,
            frame,
            accepted,
        }) {
            Ok(()) => {
                self.peak_queued.fetch_max(queued + 1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) => {
                self.peak_queued.fetch_max(queued, Ordering::Relaxed);
                return Err(RequestError::Busy);
            }
            Err(TrySendError::Closed(_)) => return Err(RequestError::Offline),
        }

        match tokio::time::timeout(self.send_timeout, accepted_rx).await {
            // No frame was accepted inside the bound; the serve loop closes the channel itself.
            Err(_) => return Err(RequestError::SendTimeout),
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => return Err(error),
            // The serving task ended before it could accept the frame.
            Ok(Err(_)) => return Err(RequestError::Disconnected),
        }

        // The answer has its own bound: a device that accepted the frame and then stopped working
        // must not hold the operator's request open forever.
        match tokio::time::timeout(reply, receiver).await {
            Err(_) => Err(RequestError::ReplyTimeout),
            Ok(Ok(answer)) => answer,
            // The sender was dropped: the channel closed without answering.
            Ok(Err(_)) => Err(RequestError::Disconnected),
        }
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
            let mut owners = lock(&self.owners);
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
        lock(&self.streams).insert(id, sink);
        let guard = StreamSubscription {
            streams: &self.streams,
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
        lock(&self.streams).remove(&sub);
        let outbound = lock(&self.live)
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

    /// Wait for a live channel and claim a waiter slot on it, or `None` when the bound expires.
    ///
    /// The sender is inserted while the live map is held, so a channel cannot be replaced between
    /// "found" and "waiting on it": either the request is registered before the replacement clears
    /// the pending set, or it finds the replacement.
    async fn wait_for_channel(
        &self,
        device_id: &str,
        id: u64,
    ) -> Option<(mpsc::Sender<Outbound>, Pending, oneshot::Receiver<Answer>)> {
        let deadline = tokio::time::Instant::now() + RECONNECT_WAIT;

        loop {
            // Interest is registered before the map is read: a channel that opens between the read
            // and the await must still wake this waiter. `notify_waiters` does not store a permit.
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            {
                let live = lock(&self.live);
                if let Some(channel) = live.get(device_id) {
                    let (sender, receiver) = oneshot::channel();
                    lock(&channel.pending).insert(id, sender);
                    return Some((channel.outbound.clone(), channel.pending.clone(), receiver));
                }
            }

            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                return None;
            }
        }
    }
}

//! The request path on a device channel.
//!
//! A request forwards one MCP call with its grant and waits for the device's answer. The waiter
//! slot rule it shares with the subscription path: the waiter is registered on the live channel
//! while the registry holds it, so a replacement can neither inherit a waiter nor lose one.
//! `wait_for_channel` is that shared claim, kept here and read from [`super::subscribe`] too.
//!
//! The socket and the serve loop stay in [`super`]; this module owns only what a caller's
//! request does on the way to the device.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};

use super::guards::{InFlight, PendingGuard};
use super::{
    lock, Answer, Answered, ChannelRegistry, Outbound, Pending, Reply, RequestAuth, RequestError,
    RECONNECT_WAIT,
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

    /// Wait for a live channel and claim a waiter slot on it, or `None` when the bound expires.
    ///
    /// The sender is inserted while the live map is held, so a channel cannot be replaced between
    /// "found" and "waiting on it": either the request is registered before the replacement clears
    /// the pending set, or it finds the replacement.
    pub(super) async fn wait_for_channel(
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
                let live = lock(&self.state.live);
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

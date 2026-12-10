//! The entry's request half of the device console channel.
//!
//! The console link ([`crate::console`]) is one WebSocket the device opened: the console sends
//! frames and the device answers them. The entry door needs the opposite direction for its two
//! bootstrap calls, so this module keeps a small in-flight map on the same socket: a request is
//! assigned an id, written as an [`EntryCall`] frame, and its answer is delivered back to the
//! waiting caller by [`deliver_reply`].
//!
//! **Bounded, correlated, and never trusted by position.** At most [`MAX_IN_FLIGHT`] calls wait at
//! once, every waiter is keyed by the id it wrote, an answer for an id nobody waits for is dropped,
//! and a call that waits longer than [`REPLY_TIMEOUT`] gives up and forgets its id - so a late
//! answer cannot reach a later request.
//!
//! The link is installed by the serve loop that owns the socket, per process (one device has one
//! console link); with no link installed, an entry call is simply unavailable.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use summrise_protocol::{EntryCall, EntryReply};

use crate::console::Outbound;
use crate::entry::upstream::{ControlPlane, UpstreamError, UpstreamFuture};

/// The most entry calls in flight at once.
pub(crate) const MAX_IN_FLIGHT: usize = 16;

/// How long one entry call waits for the console's answer.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

type Pending = Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<EntryReply>>>>;

/// The write half and the in-flight map of one live console socket.
#[derive(Clone)]
pub(crate) struct EntryLink {
    /// The socket's one writer: the serve loop drains this channel onto the wire.
    outbound: tokio::sync::mpsc::Sender<Outbound>,
    pending: Pending,
    next_id: Arc<AtomicU64>,
}

/// The process's current link, replaced whenever a socket opens.
static LINK: OnceLock<Mutex<Option<EntryLink>>> = OnceLock::new();

fn cell() -> MutexGuard<'static, Option<EntryLink>> {
    LINK.get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl EntryLink {
    /// A link over one socket's writer.
    pub(crate) fn new(outbound: tokio::sync::mpsc::Sender<Outbound>) -> Self {
        Self {
            outbound,
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Register one waiter if the in-flight cap still has room, checking the bound and
    /// inserting under the same lock so a concurrent burst can never admit more than
    /// [`MAX_IN_FLIGHT`] waiters however threads interleave.
    fn try_insert(&self, id: u64, sender: tokio::sync::oneshot::Sender<EntryReply>) -> bool {
        let mut pending = self.pending.lock().expect("the entry pending map");
        if pending.len() >= MAX_IN_FLIGHT {
            return false;
        }
        pending.insert(id, sender);
        true
    }

    /// Ask the control plane one question and wait for its correlated answer.
    async fn call(&self, call: EntryCall) -> Result<EntryReply, UpstreamError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, answer) = tokio::sync::oneshot::channel();
        if !self.try_insert(id, sender) {
            return Err(UpstreamError::Unavailable);
        }
        let frame = summrise_protocol::Frame::entry(id, call);
        let value = serde_json::to_value(frame).map_err(|_| UpstreamError::Malformed)?;
        if self.outbound.send(Outbound::Answer(value)).await.is_err() {
            self.pending
                .lock()
                .expect("the entry pending map")
                .remove(&id);
            return Err(UpstreamError::Unavailable);
        }
        match tokio::time::timeout(REPLY_TIMEOUT, answer).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(UpstreamError::Unavailable),
            Err(_) => {
                self.pending
                    .lock()
                    .expect("the entry pending map")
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

/// Route one inbound text as an entry reply; `true` when it was one.
///
/// An answer for an id nobody waits for is dropped: a stale or hostile frame must never reach a
/// different request.
pub(crate) fn deliver_reply(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let Some(reply) = value.get("entry_reply") else {
        return false;
    };
    let Some(id) = value.get("id").and_then(serde_json::Value::as_u64) else {
        return true;
    };
    let mut reply = serde_json::from_value::<EntryReply>(reply.clone())
        .unwrap_or_else(|_| EntryReply::refused("malformed"));
    // A reply is bounded like a request: a body over the wire's cap is refused whole rather than
    // buffered into the entry's small state.
    if serde_json::to_vec(&reply.body).map_or(true, |body| {
        body.len() > summrise_protocol::MAX_ENTRY_BODY_BYTES
    }) {
        reply = EntryReply::refused("malformed");
    }
    if let Some(link) = cell().as_ref() {
        if let Some(sender) = link
            .pending
            .lock()
            .expect("the entry pending map")
            .remove(&id)
        {
            let _ = sender.send(reply);
        }
    }
    true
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::AtomicUsize;

    /// The in-flight cap is atomic: registration checks the bound and inserts in one lock, so
    /// a concurrent burst admits at most MAX_IN_FLIGHT waiters however threads interleave.
    #[test]
    fn the_in_flight_cap_holds_under_concurrent_registration() {
        let (outbound, _dropped) = tokio::sync::mpsc::channel(1);
        let link = EntryLink::new(outbound);
        let admitted = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for index in 0..(MAX_IN_FLIGHT * 4) as u64 {
                let link = link.clone();
                let admitted = Arc::clone(&admitted);
                scope.spawn(move || {
                    let (sender, _answer) = tokio::sync::oneshot::channel();
                    if link.try_insert(index + 1, sender) {
                        admitted.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert_eq!(
            admitted.load(Ordering::SeqCst),
            MAX_IN_FLIGHT,
            "concurrent registration must admit exactly the cap, never more"
        );
        assert_eq!(
            link.pending.lock().expect("the entry pending map").len(),
            MAX_IN_FLIGHT
        );
    }

    /// One exchange round trip over an in-memory console socket: the frame the entry wrote, the
    /// correlated reply, and the refusals the channel itself enforces.
    #[tokio::test]
    async fn an_auth_exchange_round_trips_over_the_device_channel() {
        let (outbound, mut written) = tokio::sync::mpsc::channel(8);
        install(EntryLink::new(outbound));

        let call = EntryCall::new(
            summrise_protocol::ENTRY_OP_EXCHANGE,
            json!({ "holder": "ab".repeat(32), "credential": { "token": "cd".repeat(32) } }),
        );
        let asking = tokio::spawn(async move { entry_call(call).await });

        // The frame on the wire is the console's request shape, with the entry envelope on it.
        let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
            panic!("the entry writes a text frame");
        };
        assert_eq!(frame["entry"]["op"], "auth.exchange");
        assert_eq!(frame["entry"]["v"], 1);
        let id = frame["id"].as_u64().expect("a correlation id");

        // An answer for another id reaches nobody; the one for this id does.
        assert!(deliver_reply(
            &json!({ "id": id + 1, "entry_reply": EntryReply::ok(json!({"assertion": "wrong"})) })
                .to_string()
        ));
        assert!(deliver_reply(
            &json!({ "id": id, "entry_reply": EntryReply::ok(json!({"assertion": "right"})) })
                .to_string()
        ));
        let reply = asking.await.expect("the task joins").expect("an answer");
        assert_eq!(reply.body["assertion"], "right");

        // An oversized reply is refused whole, never handed to the caller.
        let asking = tokio::spawn(async move {
            entry_call(EntryCall::new(
                summrise_protocol::ENTRY_OP_REFRESH,
                json!({}),
            ))
            .await
        });
        let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
            panic!("the entry writes a text frame");
        };
        let id = frame["id"].as_u64().expect("a correlation id");
        let huge = "a".repeat(summrise_protocol::MAX_ENTRY_BODY_BYTES + 1);
        assert!(deliver_reply(
            &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": huge })) }).to_string()
        ));
        let reply = asking
            .await
            .expect("the task joins")
            .expect("a correlated answer");
        assert!(!reply.ok);
        assert_eq!(reply.body["error"], "malformed");
    }
}

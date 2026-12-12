//! Serving one device channel, and reading back what it stored.
//!
//! [`ChannelRegistry::serve`] is the loop that owns one upgraded socket: it writes what the
//! console queues, pumps stream frames, and hands every inbound frame to the inbound dispatch,
//! storing what the device reported. The readers beside it are those stored facts read back -
//! the host report, the update story, the resume cursor and the claimed gaps.
//!
//! The socket's types and the registry's state stay in [`super`]; this module owns the loop.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use axum::extract::ws::{close_code, CloseFrame, Message, WebSocket};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::audit::DeviceGapClaim;

use super::inbound::deliver;
use super::{
    lock, ChannelRegistry, EntryIngress, Outbound, PumpItem, RequestError, StreamRegistration,
    CHANNEL_CAPACITY,
};

impl ChannelRegistry {
    /// The host facts the device last sent, if it has sent any.
    pub(crate) fn host(&self, device_id: &str) -> Option<serde_json::Value> {
        lock(&self.hosts).get(device_id).cloned()
    }

    /// The update story the device last sent, if it has sent one.
    pub(crate) fn update(&self, device_id: &str) -> Option<serde_json::Value> {
        lock(&self.updates).get(device_id).cloned()
    }

    /// The sequence a reopening subscription should ask the device for: one after the last row
    /// this console saw, or [`u64::MAX`] when it has seen none (a first connect is live-only).
    pub(super) fn events_from(&self, device_id: &str) -> u64 {
        lock(&self.event_seqs)
            .get(device_id)
            .map_or(u64::MAX, |seq| seq.saturating_add(1))
    }

    /// The current device claims, for a fleet read to merge with the audit's own pairs.
    pub(crate) fn device_gaps(&self) -> HashMap<String, DeviceGapClaim> {
        lock(&self.device_gaps).clone()
    }

    /// Serve one upgraded socket until it closes or is replaced.
    pub(crate) async fn serve(&self, device_id: String, mut socket: WebSocket) {
        let mut open = self.open(&device_id).await;

        // Subscribe to the device's own journal before serving requests: every session event the
        // device publishes arrives as a `{"evt":...}` frame and is relayed to the page's stream.
        // A first connect is live-only; a reconnect resumes one past the last row this console saw,
        // so the rows written while the socket was down are not lost. A cursor retention has passed
        // is answered by the device with a reset frame.
        let events_id = self.next_request.fetch_add(1, Ordering::SeqCst);
        let from_seq = self.events_from(&device_id);
        let subscribe =
            serde_json::to_string(&summrise_protocol::Frame::events(events_id, from_seq))
                .expect("the frame serializes");
        if socket.send(Message::Text(subscribe)).await.is_err() {
            self.close(&device_id, open.generation, &open.pending).await;
            return;
        }

        // Stream frames do not fit the unary command queue: a spawned stream task sends each
        // frame into this pump, and the select below writes it on the same socket. Capacity is
        // the channel capacity (ruling C1(A): 64), so a fast inner stream is bounded by backpressure
        // rather than by an unbounded buffer.
        let (pump_tx, mut pump_rx) = mpsc::channel::<(u64, PumpItem)>(CHANNEL_CAPACITY);
        // One registration per open stream: the feed its upstream frames ask and its cursor.
        let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
        // Stream tasks spawned by this channel, aborted when the socket ends.
        let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();

        loop {
            tokio::select! {
                command = open.commands.recv() => match command {
                    Some(Outbound::Text { id, frame, accepted }) => {
                        // A request that already gave up must not be written to the device late.
                        if !lock(&open.pending).contains_key(&id) {
                            let _ = accepted.send(Err(RequestError::SendTimeout));
                            continue;
                        }
                        match tokio::time::timeout(self.send_timeout, socket.send(Message::Text(frame))).await {
                            Ok(Ok(())) => {
                                let _ = accepted.send(Ok(()));
                            }
                            Ok(Err(_)) => {
                                // A send error does not prove that no bytes reached the device.
                                let _ = accepted.send(Err(RequestError::Disconnected));
                                break;
                            }
                            Err(_) => {
                                // The socket did not finish accepting the frame inside the bound.
                                let _ = accepted.send(Err(RequestError::SendTimeout));
                                break;
                            }
                        }
                    }
                    Some(Outbound::Close(reason)) => {
                        let frame = CloseFrame {
                            code: close_code::AGAIN,
                            reason: reason.into(),
                        };
                        let _ = socket.send(Message::Close(Some(frame))).await;
                        break;
                    }
                    Some(Outbound::Control { frame }) => {
                        // A control frame is not a call: no pending waiter and no answer to read.
                        if socket.send(Message::Text(frame)).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                },
                pumped = pump_rx.recv() => match pumped {
                    Some((id, PumpItem::Stream(frame))) => {
                        // A terminal frame closes its registration; the id is not reused by
                        // this stream after it.
                        let terminal = frame.kind != summrise_protocol::StreamKind::Chunk;
                        let text = serde_json::to_string(&summrise_protocol::Frame::entry_stream(id, frame))
                            .expect("the frame serializes");
                        if socket.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                        if terminal {
                            registrations.remove(&id);
                        }
                    }
                    Some((id, PumpItem::Reply(reply))) => {
                        registrations.remove(&id);
                        let text = json!({ "id": id, "entry_reply": reply }).to_string();
                        if socket.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    // All senders gone would mean this channel's stream tasks ended; the
                    // channel's own sender is still held here, so this ends the loop only if
                    // that changes.
                    None => break,
                },
                incoming = socket.recv() => match incoming {
                    Some(Ok(message)) => {
                        // Every inbound frame is evidence the device is there: the host report, an
                        // answer, a ping. Record it before the content is parsed, so a malformed
                        // frame still proves the socket is alive.
                        self.record_frame(&device_id, open.generation);
                        if let Message::Text(text) = message {
                            // The entry stream half is intercepted first: a stream call is
                            // spawned into the pump, an upstream frame goes to the receive arm,
                            // and neither is handed to the unary answer parser.
                            match self
                                .entry_ingress(
                                    &device_id,
                                    &text,
                                    &pump_tx,
                                    &mut registrations,
                                    &mut tasks,
                                )
                                .await
                            {
                                EntryIngress::Handled => continue,
                                EntryIngress::PassThrough => {}
                            }
                            // An entry call is the device asking this console a question, not an
                            // answer to one: reply on the same socket, correlated by the frame id,
                            // and never hand it to the answer parser.
                            if let Some(reply) = self.entry_answer(&device_id, &text).await {
                                if socket.send(Message::Text(reply)).await.is_err() {
                                    break;
                                }
                                continue;
                            }
                            if let Some(frame) = deliver(&open.pending, &self.streams, &text) {
                                if let Some(gap_ms) = frame.gap_ms {
                                    self.record_channel_gap(&device_id, open.generation, gap_ms);
                                }
                                if let Some(facts) = frame.host {
                                    self.announce_host(&device_id, facts);
                                }
                                if frame.status {
                                    if let Some(epoch) = frame.epoch {
                                        self.record_applied_epoch(&device_id, epoch);
                                    }
                                    if let Some(epoch) = frame.revocation_epoch {
                                        self.record_applied_revocation_epoch(&device_id, epoch);
                                    }
                                    match frame.control_state {
                                        // The device can apply a fact now: write the one owed.
                                        Some(version) => {
                                            self.announce_control_state(&device_id, version);
                                            self.send_pending_control(&device_id, (self.now)());
                                        }
                                        // An old device can never apply one; do not count it
                                        // stuck for ever. A later join re-offers the epoch.
                                        None => {
                                            lock(&self.control).forget_pending(&device_id);
                                        }
                                    }
                                    match frame.revocation_state {
                                        // The device can apply a snapshot now: write the one owed.
                                        Some(version) => {
                                            self.announce_revocations(&device_id, version);
                                            self.send_pending_revocation(
                                                &device_id,
                                                (self.now)(),
                                            );
                                        }
                                        // An old device can never apply one; do not count it
                                        // stuck for ever. A later join re-offers the snapshot.
                                        None => {
                                            lock(&self.revocation).forget_pending(&device_id);
                                        }
                                    }
                                }
                                if let Some(services) = frame.services {
                                    self.register_services(&device_id, open.generation, &services);
                                }
                                if let Some(update) = frame.update {
                                    self.announce_update(&device_id, update);
                                }
                                if let Some(reset) = frame.reset {
                                    // Retention took a range the page can no longer replay from
                                    // the journal; the reset names what is missing, so the page
                                    // can refetch rather than silently show a gap.
                                    let value = json!({
                                        "device_reset": { "device": device_id, "reset": reset }
                                    });
                                    if let Some(audit) = &self.audit {
                                        audit.publish(value);
                                    }
                                }
                                if let Some(event) = frame.events {
                                    if let Some(seq) =
                                        event.pointer("/event/seq").and_then(Value::as_u64)
                                    {
                                        self.record_event_seq(&device_id, seq);
                                    }
                                    // A call this console proxied is already a row from its own
                                    // audit; the device's half of the same call is the journal's
                                    // record, not a second row on the page. Every other call event
                                    // — the panel's, a mesh peer's, a direct loopback client's — is
                                    // work only the journal knows about, so it is relayed.
                                    let call = event.get("call").is_some()
                                        || event
                                            .get("event")
                                            .and_then(|envelope| envelope.get("type"))
                                            .and_then(Value::as_str)
                                            .is_some_and(|kind| kind.starts_with("call."));
                                    if call && !self.relays_call(&event) {
                                        continue;
                                    }
                                    let value = json!({
                                        "device_event": { "device": device_id, "event": event }
                                    });
                                    // The audit owns the live broadcast and the page's bounded
                                    // reconnect buffer; the channel is only the producer.
                                    if let Some(audit) = &self.audit {
                                        audit.publish(value);
                                    }
                                }
                            }
                        }
                    }
                    Some(Err(_)) | None => break,
                },
            }
        }

        // The socket is gone: no stream frame can be delivered any more, so the stream tasks
        // are aborted (dropping their inner responses) rather than left to hold the pump.
        for task in tasks {
            task.abort();
        }

        // Close first, then fail whatever this channel was waiting for. Removing the channel from
        // the registry before clearing its pending set closes the window in which a request could
        // find the dying channel and register a waiter whose sender then nobody drops. The close
        // also writes the `device.left` line the fleet needs, after the pending set is cleared so no
        // waiter waits on the audit's disk.
        self.close(&device_id, open.generation, &open.pending).await;
    }
}

//! The read half of a served socket: what one inbound frame is.
//!
//! [`ChannelRegistry::read_frame`] is the dispatch the serve loop's `socket.recv()` arm calls for
//! every text frame. The entry stream half is intercepted first, then an entry call is answered on
//! the same socket, and only what is left goes to the unary answer parser and the stored facts.
//!
//! The loop that owns the socket stays in [`super`], and the registry's state stays in the
//! grandparent.

use std::collections::HashMap;

use axum::extract::ws::{Message, WebSocket};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::super::inbound::deliver;
use super::super::{lock, ChannelRegistry, EntryIngress, Pending, PumpItem, StreamRegistration};

impl ChannelRegistry {
    /// Dispatch one inbound text frame: the entry stream half, an entry answer, then the parser.
    ///
    /// Answers `false` only when the socket is gone (an entry reply could not be written) and the
    /// serve loop must end; `true` keeps serving.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn read_frame(
        &self,
        socket: &mut WebSocket,
        device_id: &str,
        generation: u64,
        pending: &Pending,
        text: &str,
        pump: &mpsc::Sender<(u64, PumpItem)>,
        registrations: &mut HashMap<u64, StreamRegistration>,
        tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    ) -> bool {
        // The entry stream half is intercepted first: a stream call is spawned into the pump, an
        // upstream frame goes to the receive arm, and neither is handed to the unary answer parser.
        match self
            .entry_ingress(device_id, text, pump, registrations, tasks)
            .await
        {
            EntryIngress::Handled => return true,
            EntryIngress::PassThrough => {}
        }
        // An entry call is the device asking this console a question, not an answer to one: reply
        // on the same socket, correlated by the frame id, and never hand it to the answer parser.
        if let Some(reply) = self.entry_answer(device_id, text).await {
            return socket.send(Message::Text(reply)).await.is_ok();
        }
        if let Some(frame) = deliver(pending, &self.state.streams, text) {
            if let Some(gap_ms) = frame.gap_ms {
                self.record_channel_gap(device_id, generation, gap_ms);
            }
            if let Some(facts) = frame.host {
                self.announce_host(device_id, facts);
            }
            if frame.status {
                if let Some(epoch) = frame.epoch {
                    self.record_applied_epoch(device_id, epoch);
                }
                if let Some(epoch) = frame.revocation_epoch {
                    self.record_applied_revocation_epoch(device_id, epoch);
                }
                match frame.control_state {
                    // The device can apply a fact now: write the one owed.
                    Some(version) => {
                        self.announce_control_state(device_id, version);
                        self.send_pending_control(device_id, (self.now)());
                    }
                    // An old device can never apply one; do not count it stuck for ever. A later
                    // join re-offers the epoch.
                    None => {
                        lock(&self.control).forget_pending(device_id);
                    }
                }
                match frame.revocation_state {
                    // The device can apply a snapshot now: write the one owed.
                    Some(version) => {
                        self.announce_revocations(device_id, version);
                        self.send_pending_revocation(device_id, (self.now)());
                    }
                    // An old device can never apply one; do not count it stuck for ever. A later
                    // join re-offers the snapshot.
                    None => {
                        lock(&self.revocation).forget_pending(device_id);
                    }
                }
            }
            if let Some(services) = frame.services {
                self.register_services(device_id, generation, &services);
            }
            if let Some(update) = frame.update {
                self.announce_update(device_id, update);
            }
            if let Some(reset) = frame.reset {
                // Retention took a range the page can no longer replay from the journal; the reset
                // names what is missing, so the page can refetch rather than silently show a gap.
                let value = json!({
                    "device_reset": { "device": device_id, "reset": reset }
                });
                if let Some(audit) = &self.audit {
                    audit.publish(value);
                }
            }
            if let Some(event) = frame.events {
                if let Some(seq) = event.pointer("/event/seq").and_then(Value::as_u64) {
                    self.record_event_seq(device_id, seq);
                }
                // A call this console proxied is already a row from its own audit; the device's
                // half of the same call is the journal's record, not a second row on the page.
                // Every other call event - the panel's, a mesh peer's, a direct loopback
                // client's - is work only the journal knows about, so it is relayed.
                let call = event.get("call").is_some()
                    || event
                        .get("event")
                        .and_then(|envelope| envelope.get("type"))
                        .and_then(Value::as_str)
                        .is_some_and(|kind| kind.starts_with("call."));
                if call && !self.relays_call(&event) {
                    return true;
                }
                let value = json!({
                    "device_event": { "device": device_id, "event": event }
                });
                // The audit owns the live broadcast and the page's bounded reconnect buffer; the
                // channel is only the producer.
                if let Some(audit) = &self.audit {
                    audit.publish(value);
                }
            }
        }
        true
    }
}

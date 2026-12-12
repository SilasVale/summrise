//! Serving one device channel, and reading back what it stored.
//!
//! [`ChannelRegistry::serve`] is the loop that owns one upgraded socket: it writes what the
//! console queues, pumps stream frames, and hands every inbound frame to the inbound dispatch,
//! storing what the device reported. The write arms live in [`write`] and the inbound dispatch in
//! [`read`]; the readers beside the loop are those stored facts read back - the host report, the
//! update story, the resume cursor and the claimed gaps.
//!
//! The socket's types and the registry's state stay in [`super`]; this module owns the loop.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use axum::extract::ws::{Message, WebSocket};
use tokio::sync::mpsc;

use crate::audit::DeviceGapClaim;

use super::{lock, ChannelRegistry, PumpItem, StreamRegistration, CHANNEL_CAPACITY};

mod read;
mod write;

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
                command = open.commands.recv() => {
                    if !self.write_outbound(&mut socket, &open.pending, command).await {
                        break;
                    }
                }
                pumped = pump_rx.recv() => {
                    if !self.write_pumped(&mut socket, &mut registrations, pumped).await {
                        break;
                    }
                }
                incoming = socket.recv() => match incoming {
                    Some(Ok(message)) => {
                        // Every inbound frame is evidence the device is there: the host report, an
                        // answer, a ping. Record it before the content is parsed, so a malformed
                        // frame still proves the socket is alive.
                        self.record_frame(&device_id, open.generation);
                        if let Message::Text(text) = message {
                            if !self
                                .read_frame(
                                    &mut socket,
                                    &device_id,
                                    open.generation,
                                    &open.pending,
                                    &text,
                                    &pump_tx,
                                    &mut registrations,
                                    &mut tasks,
                                )
                                .await
                            {
                                break;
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

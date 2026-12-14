//! The write half of a served socket: what the console queued, and what the streams pumped.
//!
//! [`ChannelRegistry::write_outbound`] is the serve loop's `open.commands.recv()` arm: the
//! console's own frames, each carrying the waiter its answer will reach. [`ChannelRegistry::
//! write_pumped`] is the `pump_rx.recv()` arm: frames a spawned stream task produced. Both answer
//! whether the loop may continue - a socket that cannot be written ends it.
//!
//! The loop that owns the socket stays in [`super`], and the registry's state stays in the
//! grandparent.

use std::collections::HashMap;

use axum::extract::ws::{close_code, CloseFrame, Message, WebSocket};
use serde_json::json;

use super::super::{
    lock, ChannelRegistry, Outbound, Pending, PumpItem, RequestError, StreamRegistration,
};

impl ChannelRegistry {
    /// Write one command the console queued for this socket; `false` ends the serve loop.
    pub(super) async fn write_outbound(
        &self,
        socket: &mut WebSocket,
        pending: &Pending,
        command: Option<Outbound>,
    ) -> bool {
        match command {
            Some(Outbound::Text {
                id,
                frame,
                accepted,
            }) => {
                // A request that already gave up must not be written to the device late.
                if !lock(pending).contains_key(&id) {
                    let _ = accepted.send(Err(RequestError::SendTimeout));
                    return true;
                }
                match tokio::time::timeout(self.send_timeout, socket.send(Message::Text(frame)))
                    .await
                {
                    Ok(Ok(())) => {
                        let _ = accepted.send(Ok(()));
                        true
                    }
                    Ok(Err(_)) => {
                        // A send error does not prove that no bytes reached the device.
                        let _ = accepted.send(Err(RequestError::Disconnected));
                        false
                    }
                    Err(_) => {
                        // The socket did not finish accepting the frame inside the bound.
                        let _ = accepted.send(Err(RequestError::SendTimeout));
                        false
                    }
                }
            }
            Some(Outbound::Close(reason)) => {
                let frame = CloseFrame {
                    code: close_code::AGAIN,
                    reason: reason.into(),
                };
                let _ = socket.send(Message::Close(Some(frame))).await;
                false
            }
            Some(Outbound::Control { frame }) => {
                // A control frame is not a call: no pending waiter and no answer to read.
                socket.send(Message::Text(frame)).await.is_ok()
            }
            None => false,
        }
    }

    /// Write one item a stream task pumped for this socket; `false` ends the serve loop.
    pub(super) async fn write_pumped(
        &self,
        socket: &mut WebSocket,
        registrations: &mut HashMap<u64, StreamRegistration>,
        pumped: Option<(u64, PumpItem)>,
    ) -> bool {
        match pumped {
            Some((id, PumpItem::Stream(frame))) => {
                // A terminal frame closes its registration; the id is not reused by this stream
                // after it.
                let terminal = frame.kind != summrise_protocol::StreamKind::Chunk;
                let text =
                    serde_json::to_string(&summrise_protocol::Frame::entry_stream(id, frame))
                        .expect("the frame serializes");
                if socket.send(Message::Text(text)).await.is_err() {
                    return false;
                }
                if terminal {
                    registrations.remove(&id);
                }
                true
            }
            Some((id, PumpItem::Reply(reply))) => {
                registrations.remove(&id);
                let text = json!({ "id": id, "entry_reply": reply }).to_string();
                socket.send(Message::Text(text)).await.is_ok()
            }
            // All senders gone would mean this channel's stream tasks ended; the channel's own
            // sender is still held here, so this ends the loop only if that changes.
            None => false,
        }
    }
}

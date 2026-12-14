//! Channel lifecycle: the live socket's join, replacement, close and revocation.
//!
//! Extracted from `channels.rs` as the next cut of splitting that module. These are the writes to
//! the registry's live map and the boundary lines they append: `open` installs (or replaces) the
//! channel, `close` forgets it when its task ends, `disconnect` is the operator's revocation, and
//! `record_boundary` is the one audit writer both boundaries share. The socket loops stay in
//! [`super::serve`], and the presence reads they feed stay in the parent.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

use crate::audit;
use crate::audit::Caller;

use super::state::Live;
use super::{
    lock, ChannelRegistry, OpenChannel, Outbound, Pending, RequestError, CHANNEL_CAPACITY,
};

impl ChannelRegistry {
    /// Close a device's live channel, because the operator revoked it.
    ///
    /// The socket is asked to close and then removed from the registry, which fails every request
    /// waiting on it. A device that reconnects is refused by the registry's token check: removing the
    /// registration is what makes the revocation stick, this is what makes it immediate.
    pub(crate) fn disconnect(&self, device_id: &str) {
        let removed = lock(&self.state.live).remove(device_id);
        if let Some(live) = removed {
            // The serve loop treats a full queue as "already wedged" and closes on its own bound.
            let _ = live
                .outbound
                .try_send(Outbound::Close("the operator revoked this device"));
            // Pending includes frames already accepted by the socket; their outcome is unknown.
            for (_, sender) in lock(&live.pending).drain() {
                let _ = sender.send(Err(RequestError::Disconnected));
            }
        }
        lock(&self.announced.versions).remove(device_id);
        lock(&self.announced.names).remove(device_id);
        // A revoked device serves nothing: its registration goes with the channel.
        let owner = lock(&self.state.owners)
            .get(device_id)
            .copied()
            .unwrap_or(self.local);
        lock(&self.directory).remove(&owner, device_id);
        // A removed device's last-seen moment belonged to a registration that no longer exists; a
        // later registration under the same key must not inherit it.
        lock(&self.state.last_frames).remove(device_id);
        // A revoked device is owed nothing and has applied nothing this registry still knows: the
        // next join offers the current epoch again, and the ledger keeps no entry per dead id.
        lock(&self.control).forget(device_id);
    }

    /// Register a socket as the device's live channel, replacing and closing any predecessor.
    ///
    /// **THE JOIN IS A LINE, NOT A MEMORY.** The moment this channel becomes the live one is what
    /// the fleet subtracts the previous `device.left` from, so it is recorded where a restart can
    /// read it. A replacement writes a second `device.joined` with no `device.left` between: the
    /// device was up the whole time, and the derivation reads that as no absence.
    pub(super) async fn open(&self, device_id: &str) -> OpenChannel {
        // A channel the legacy path opens belongs to this store's namespace. A real owner recorded
        // by Task 8 survives a reconnect, so a re-open never reclassifies an admitted device.
        let owner = *lock(&self.state.owners)
            .entry(device_id.to_owned())
            .or_insert(self.local);
        let joined_at = (self.now)();
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let (outbound, commands) = mpsc::channel(CHANNEL_CAPACITY);
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));

        let replaced = {
            let mut live = lock(&self.state.live);
            live.insert(
                device_id.to_owned(),
                Live {
                    generation,
                    joined_at_ms: joined_at,
                    outbound,
                    pending: pending.clone(),
                    last_frame_ms: None,
                },
            )
        };

        if let Some(replaced) = replaced {
            // Fail the old requests now; the old socket is closed by its own task. A full queue
            // means that task is already stuck in a send and will close on its own send bound.
            lock(&replaced.pending).clear();
            let _ = replaced
                .outbound
                .try_send(Outbound::Close("replaced by a new channel"));
        }

        // A registration belongs to the channel that made it. The replacement starts with none and
        // its own frame fills them in; the old socket's late frame is refused by the generation
        // guard above, so it cannot put them back.
        lock(&self.directory).remove(&owner, device_id);

        self.changed.notify_waiters();
        // A gap belongs to the join that carried it; the new generation starts with no claim.
        lock(&self.state.device_gaps).remove(device_id);
        self.record_boundary(device_id, audit::DEVICE_JOINED, joined_at)
            .await;

        OpenChannel {
            generation,
            commands,
            pending,
        }
    }

    /// Forget the channel if it is still the one this task opened, and record that it left.
    ///
    /// A replaced channel never reaches the record: its generation is not the live one any more, and
    /// the replacement already announced the join that says the device stayed up.
    pub(super) async fn close(&self, device_id: &str, generation: u64, pending: &Pending) {
        let left_at = (self.now)();
        let closed = {
            let mut live = lock(&self.state.live);
            let closed = live.get(device_id).map(|channel| channel.generation) == Some(generation);
            if closed {
                live.remove(device_id);
            }
            closed
        };
        self.changed.notify_waiters();
        // Remove the channel before clearing its waiters, so a request cannot find the dying channel
        // and register a waiter nobody will drop. The audit write comes after the waiters are told.
        lock(pending).clear();
        if closed {
            // The channel that registered these services is gone; a row that outlived it would
            // resolve a name to a machine that is not serving it.
            let owner = lock(&self.state.owners)
                .get(device_id)
                .copied()
                .unwrap_or(self.local);
            lock(&self.directory).remove(&owner, device_id);
            // An owed fact for a channel that is gone is not stuck, it is offline: the next join
            // offers the workspace's current epoch again. The applied record goes with the
            // registration that reported it, so the ledger does not grow one row per dead id.
            lock(&self.control).forget(device_id);
            self.record_boundary(device_id, audit::DEVICE_LEFT, left_at)
                .await;
        }
    }

    /// Append one channel boundary to the audit, when the console gave the registry a sink.
    ///
    /// `kind: "device"` (not `mcp`), `caller: "console"` and the event in `tool`: the page's
    /// client-call rule sees the console and never counts it, and the timeline drops the marker.
    async fn record_boundary(&self, device_id: &str, tool: &'static str, ts_ms: u64) {
        let Some(audit) = &self.audit else {
            return;
        };
        audit
            .append(&audit::Entry {
                ts_ms,
                kind: "device",
                device_id: Some(device_id),
                status: 200,
                detail: None,
                tool: Some(tool),
                token_id: None,
                caller: Some(Caller::Console),
                trace: None,
                txn: None,
                machine_seq: None,
                actor: None,
            })
            .await;
        // The boundary changed the fleet the page holds: publish it beside the line, so a page
        // that is watching does not wait for its fallback read.
        audit.publish_fleet_changed();
    }
}

//! The relay's C4 revocation ledger: the signed snapshot a device is owed and has applied.
//!
//! The console is the relay's stateful hop, and the newest signed revocation snapshot is one fact
//! it owes a device. It is kept once per device - never as a queue of frames - and the epoch a
//! device reports applying is the acknowledgement that clears it. A fact that cannot be written
//! yet stays owed and is retried, so a full queue or a reconnect costs an interval, not the fact.
//!
//! This ledger is deliberately separate from the grant epoch's in [`super::control`]: revoking one
//! peer must not invalidate every unrelated grant, and the device acknowledges the two
//! independently. The socket, the presence it needs and the frame shape stay in [`super`].

use std::collections::HashMap;

use crate::workspace::WorkspaceId;

use super::control::{control_ack_enabled, CONTROL_GATE, CONTROL_RETRY_INTERVAL};
use super::{lock, ChannelRegistry, Outbound};

/// One revocation snapshot owed to a device: the newest signed frame and when it was written.
#[derive(Debug)]
struct PendingRevocation {
    epoch: u64,
    frame: String,
    /// When this fact first became owed; the stuck gate is measured from here.
    since_ms: u64,
    /// When the console last put the frame on the device's queue, or tried and found it full.
    last_sent_ms: u64,
}

/// What each device has applied of the revocation snapshot and what it is still owed.
///
/// A separate epoch from the grant epoch, and a separate ledger: revoking one peer must not
/// invalidate every unrelated grant, and the two facts are acknowledged independently.
#[derive(Debug, Default)]
pub(super) struct RevocationDelivery {
    pending: HashMap<String, PendingRevocation>,
    applied: HashMap<String, u64>,
}

impl RevocationDelivery {
    /// Stop counting a snapshot as owed for a device that can never apply it.
    pub(super) fn forget_pending(&mut self, device_id: &str) {
        self.pending.remove(device_id);
    }
}

impl ChannelRegistry {
    /// Record the revocation version a device advertised. An absence is an old device.
    pub(crate) fn announce_revocations(&self, device_id: &str, version: u32) {
        lock(&self.revocation_features).insert(device_id.to_owned(), version);
    }

    /// Whether this device asked for signed revocation snapshots.
    pub(crate) fn supports_revocations(&self, device_id: &str) -> bool {
        lock(&self.revocation_features)
            .get(device_id)
            .is_some_and(|version| *version >= 1)
    }

    /// Send one signed revocation frame to a device that advertised support. `false` means it is
    /// offline or old; the ledger keeps the fact and the retry writes it again.
    pub(crate) fn send_revocation(&self, device_id: &str, frame: String) -> bool {
        if !self.supports_revocations(device_id) {
            return false;
        }
        let live = lock(&self.live);
        match live.get(device_id) {
            Some(channel) => channel
                .outbound
                .try_send(Outbound::Control { frame })
                .is_ok(),
            None => false,
        }
    }

    /// Record the revocation epoch a device reported applying, and clear the fact it satisfies.
    pub(crate) fn record_applied_revocation_epoch(&self, device_id: &str, epoch: u64) {
        let mut delivery = lock(&self.revocation);
        delivery.applied.insert(device_id.to_owned(), epoch);
        if delivery
            .pending
            .get(device_id)
            .is_some_and(|pending| pending.epoch <= epoch)
        {
            delivery.pending.remove(device_id);
        }
    }

    /// How many revocation snapshots are still owed to a device.
    pub(crate) fn revocation_pending(&self) -> usize {
        lock(&self.revocation).pending.len()
    }

    /// How many owed snapshots have waited past [`CONTROL_GATE`]: visible, never silently dropped.
    pub(crate) fn revocation_stuck(&self, now_ms: u64) -> usize {
        let gate = CONTROL_GATE.as_millis() as u64;
        lock(&self.revocation)
            .pending
            .values()
            .filter(|pending| now_ms.saturating_sub(pending.since_ms) >= gate)
            .count()
    }

    /// Owe a device the newest revocation snapshot, and write it now when the device can take it.
    pub(crate) fn offer_revocation(&self, device_id: &str, epoch: u64, frame: String) {
        let now = (self.now)();
        {
            let mut delivery = lock(&self.revocation);
            match delivery.pending.get(device_id) {
                Some(pending) if pending.epoch == epoch => {}
                Some(pending) if pending.epoch > epoch => return,
                _ => {
                    delivery.pending.insert(
                        device_id.to_owned(),
                        PendingRevocation {
                            epoch,
                            frame,
                            since_ms: now,
                            last_sent_ms: now,
                        },
                    );
                }
            }
        }
        self.send_pending_revocation(device_id, now);
    }

    /// Tell every device of `workspace` about `epoch`.
    pub(crate) fn broadcast_revocation(&self, workspace: &WorkspaceId, epoch: u64, frame: String) {
        let devices: Vec<String> = lock(&self.live).keys().cloned().collect();
        for device_id in devices {
            if self.owned_by(&device_id, workspace) {
                self.offer_revocation(&device_id, epoch, frame.clone());
            }
        }
    }

    /// Write a device's owed snapshot if it advertised support; keep it otherwise.
    pub(super) fn send_pending_revocation(&self, device_id: &str, now_ms: u64) -> bool {
        if !self.supports_revocations(device_id) {
            return false;
        }
        let frame = {
            let mut delivery = lock(&self.revocation);
            let Some(pending) = delivery.pending.get_mut(device_id) else {
                return false;
            };
            pending.last_sent_ms = now_ms;
            pending.frame.clone()
        };
        self.send_revocation(device_id, frame)
    }

    /// Re-send every owed snapshot whose last write is a full [`CONTROL_RETRY_INTERVAL`] old.
    pub(crate) fn retry_pending_revocations(&self, now_ms: u64) -> usize {
        if !control_ack_enabled() {
            return 0;
        }
        let interval = CONTROL_RETRY_INTERVAL.as_millis() as u64;
        let due: Vec<String> = lock(&self.revocation)
            .pending
            .iter()
            .filter(|(_, pending)| now_ms.saturating_sub(pending.last_sent_ms) >= interval)
            .map(|(device_id, _)| device_id.clone())
            .collect();
        let mut sent = 0;
        for device_id in due {
            if self.online(&device_id) && self.send_pending_revocation(&device_id, now_ms) {
                sent += 1;
            }
        }
        sent
    }
}

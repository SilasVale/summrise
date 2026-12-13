//! The relay's C4 delivery ledgers: the epoch fact and the revocation snapshot.
//!
//! The console is the relay's stateful hop, and these two facts are the state it owes a device:
//! the newest signed control frame (the workspace grant epoch) and the newest signed revocation
//! snapshot. Each is kept once per device - never as a queue of frames - and the epoch a device
//! reports applying is the acknowledgement that clears it. A fact that cannot be written yet
//! stays owed and is retried, so a full queue or a reconnect costs an interval, not the fact.
//!
//! The two ledgers are deliberately separate: revoking one peer must not invalidate every
//! unrelated grant, and the device acknowledges the two independently. This module owns only
//! the ledgers and the writes they drive; the socket, the presence it needs and the frame shape
//! stay in [`super`].

use std::collections::HashMap;
use std::time::Duration;

use crate::workspace::WorkspaceId;

use super::{lock, ChannelRegistry, Outbound};

/// How often an unapplied epoch fact is written again to a device that can apply it.
///
/// The delivery obligation is the < 60 s gate: a fact lost to a full queue or a reconnect is
/// re-sent every ten seconds, so one lost write costs at most one interval.
pub(crate) const CONTROL_RETRY_INTERVAL: Duration = Duration::from_secs(10);

/// How long an epoch fact may stay unapplied before it is counted stuck.
///
/// Stuck is not dropped: the fact is still owed and still retried. It is the visible state that
/// tells "the device is behind" from "the device ignored us".
pub(crate) const CONTROL_GATE: Duration = Duration::from_secs(60);

/// One epoch fact owed to a device: the newest signed control frame and when it was written.
#[derive(Debug)]
struct PendingControl {
    epoch: u64,
    frame: String,
    /// When this fact first became owed. The gate is measured from here, not from the last retry:
    /// a retry must not restart the clock that makes a stuck fact visible.
    since_ms: u64,
    /// When the console last put the frame on the device's queue, or tried and found it full.
    last_sent_ms: u64,
}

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

/// What each device has applied and what it is still owed.
#[derive(Debug, Default)]
pub(super) struct ControlDelivery {
    pending: HashMap<String, PendingControl>,
    applied: HashMap<String, u64>,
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

impl ControlDelivery {
    /// Forget a device entirely: it is owed nothing and has applied nothing.
    ///
    /// A revoked or departed device gets no row of its own back: the next join is offered the
    /// current epoch again, and the applied record belongs to the registration that reported it.
    pub(super) fn forget(&mut self, device_id: &str) {
        self.pending.remove(device_id);
        self.applied.remove(device_id);
    }

    /// Stop counting a fact as owed for a device that can never apply it.
    pub(super) fn forget_pending(&mut self, device_id: &str) {
        self.pending.remove(device_id);
    }
}

impl RevocationDelivery {
    /// Stop counting a snapshot as owed for a device that can never apply it.
    pub(super) fn forget_pending(&mut self, device_id: &str) {
        self.pending.remove(device_id);
    }
}

/// Whether the epoch delivery obligation (acknowledgement and retry) is on.
///
/// On by default; `SUMMRISE_C4_CONTROL_ACK=0` is the documented rollback, leaving the console with
/// the old best-effort single write. The device's status member stays additive and ignored.
fn control_ack_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !std::env::var_os("SUMMRISE_C4_CONTROL_ACK").is_some_and(|value| value == "0")
    })
}

impl ChannelRegistry {
    /// Record the control-state version a device advertised. An absence is an old device.
    pub(crate) fn announce_control_state(&self, device_id: &str, version: u32) {
        lock(&self.announced.control_features).insert(device_id.to_owned(), version);
    }

    /// Whether this device asked for signed epoch facts.
    pub(crate) fn supports_control(&self, device_id: &str) -> bool {
        lock(&self.announced.control_features)
            .get(device_id)
            .is_some_and(|version| *version >= 1)
    }

    /// Send one signed control frame to a device that advertised support. `false` means it is
    /// offline or old; the ledger keeps the fact and the retry writes it again.
    pub(crate) fn send_control(&self, device_id: &str, frame: String) -> bool {
        if !self.supports_control(device_id) {
            return false;
        }
        let live = lock(&self.state.live);
        match live.get(device_id) {
            Some(channel) => channel
                .outbound
                .try_send(Outbound::Control { frame })
                .is_ok(),
            None => false,
        }
    }

    /// Record the epoch a device reported applying, and clear the fact it satisfies.
    ///
    /// The report is the acknowledgement. It is recorded exactly, not as a maximum: a restarted
    /// device forgets its in-memory pin and reports lower, and the fact must then stay owed so the
    /// console sends it again instead of trusting an epoch the device no longer holds.
    pub(crate) fn record_applied_epoch(&self, device_id: &str, epoch: u64) {
        let mut delivery = lock(&self.control);
        delivery.applied.insert(device_id.to_owned(), epoch);
        if delivery
            .pending
            .get(device_id)
            .is_some_and(|pending| pending.epoch <= epoch)
        {
            delivery.pending.remove(device_id);
        }
    }

    /// The epoch a device last reported applying, if it reported one.
    // The observability slice (C4-6) reads this on /fleet; the ledger tests read it today.
    #[allow(dead_code)]
    pub(crate) fn applied_epoch(&self, device_id: &str) -> Option<u64> {
        lock(&self.control).applied.get(device_id).copied()
    }

    /// How many epoch facts are still owed to a device.
    pub(crate) fn control_pending(&self) -> usize {
        lock(&self.control).pending.len()
    }

    /// How many owed facts have waited past [`CONTROL_GATE`]: visible, never silently dropped.
    pub(crate) fn control_stuck(&self, now_ms: u64) -> usize {
        let gate = CONTROL_GATE.as_millis() as u64;
        lock(&self.control)
            .pending
            .values()
            .filter(|pending| now_ms.saturating_sub(pending.since_ms) >= gate)
            .count()
    }

    /// Owe a device the newest epoch fact, and write it now when the device can take it.
    ///
    /// The one path both a bump and a join take: a newer fact replaces an older one, the same fact
    /// keeps its clock (a reconnect is not a new obligation), and a full queue keeps it pending
    /// for [`Self::retry_pending_control`] instead of losing it.
    pub(crate) fn offer_epoch(&self, device_id: &str, epoch: u64, frame: String) {
        let now = (self.now)();
        {
            let mut delivery = lock(&self.control);
            match delivery.pending.get(device_id) {
                Some(pending) if pending.epoch == epoch => {}
                Some(pending) if pending.epoch > epoch => return,
                _ => {
                    delivery.pending.insert(
                        device_id.to_owned(),
                        PendingControl {
                            epoch,
                            frame,
                            since_ms: now,
                            last_sent_ms: now,
                        },
                    );
                }
            }
        }
        self.send_pending_control(device_id, now);
    }

    /// Tell every device of `workspace` about `epoch`.
    ///
    /// Every bump site calls this one helper: the bump is the revocation and the broadcast is how
    /// a connected device learns it inside the gate instead of at its next reconnect.
    pub(crate) fn broadcast_epoch(&self, workspace: &WorkspaceId, epoch: u64, frame: String) {
        let devices: Vec<String> = lock(&self.state.live).keys().cloned().collect();
        for device_id in devices {
            if self.owned_by(&device_id, workspace) {
                self.offer_epoch(&device_id, epoch, frame.clone());
            }
        }
    }

    /// Whether `workspace` owns this device's channel. An unadmitted channel is this store's own.
    fn owned_by(&self, device_id: &str, workspace: &WorkspaceId) -> bool {
        match lock(&self.state.owners).get(device_id) {
            Some(owner) => owner == workspace,
            None => true,
        }
    }

    /// Write a device's owed fact if it advertised control state; keep it otherwise.
    pub(super) fn send_pending_control(&self, device_id: &str, now_ms: u64) -> bool {
        if !self.supports_control(device_id) {
            return false;
        }
        let frame = {
            let mut delivery = lock(&self.control);
            let Some(pending) = delivery.pending.get_mut(device_id) else {
                return false;
            };
            pending.last_sent_ms = now_ms;
            pending.frame.clone()
        };
        self.send_control(device_id, frame)
    }

    /// Re-send every owed fact whose last write is a full [`CONTROL_RETRY_INTERVAL`] old.
    ///
    /// The one interval task calls it; a test calls it with an injected clock and never sleeps.
    /// Answers how many facts it wrote again. `SUMMRISE_C4_CONTROL_ACK=0` is the rollback: no
    /// retry, each fact written once as before.
    pub(crate) fn retry_pending_control(&self, now_ms: u64) -> usize {
        if !control_ack_enabled() {
            return 0;
        }
        let interval = CONTROL_RETRY_INTERVAL.as_millis() as u64;
        let due: Vec<String> = lock(&self.control)
            .pending
            .iter()
            .filter(|(_, pending)| now_ms.saturating_sub(pending.last_sent_ms) >= interval)
            .map(|(device_id, _)| device_id.clone())
            .collect();
        let mut sent = 0;
        for device_id in due {
            if self.online(&device_id) && self.send_pending_control(&device_id, now_ms) {
                sent += 1;
            }
        }
        sent
    }

    /// Record the revocation version a device advertised. An absence is an old device.
    pub(crate) fn announce_revocations(&self, device_id: &str, version: u32) {
        lock(&self.announced.revocation_features).insert(device_id.to_owned(), version);
    }

    /// Whether this device asked for signed revocation snapshots.
    pub(crate) fn supports_revocations(&self, device_id: &str) -> bool {
        lock(&self.announced.revocation_features)
            .get(device_id)
            .is_some_and(|version| *version >= 1)
    }

    /// Send one signed revocation frame to a device that advertised support. `false` means it is
    /// offline or old; the ledger keeps the fact and the retry writes it again.
    pub(crate) fn send_revocation(&self, device_id: &str, frame: String) -> bool {
        if !self.supports_revocations(device_id) {
            return false;
        }
        let live = lock(&self.state.live);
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
        let devices: Vec<String> = lock(&self.state.live).keys().cloned().collect();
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

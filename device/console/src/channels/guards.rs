//! The guards that release a channel's bookkeeping when a request ends.
//!
//! Extracted from `channels.rs` as the next cut of splitting that module. Each guard owns one
//! entry that must go away exactly once - an in-flight slot, a pending waiter, a subscription's
//! sink - and does it in `Drop`, so an early return, a timeout or a disconnect cannot leak it.
//! The request paths that construct them are in [`super::request`].

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::mpsc;

use super::{lock, ChannelRegistry, Pending, RequestError, MAX_IN_FLIGHT_PER_DEVICE};

/// Counts one device's in-flight requests and releases the slot when dropped.
pub(super) struct InFlight<'a> {
    registry: &'a ChannelRegistry,
    device_id: String,
}

impl<'a> InFlight<'a> {
    pub(super) fn begin(
        registry: &'a ChannelRegistry,
        device_id: &str,
    ) -> Result<Self, RequestError> {
        let mut counts = lock(&registry.in_flight);
        let count = counts.entry(device_id.to_owned()).or_insert(0);
        if *count >= MAX_IN_FLIGHT_PER_DEVICE {
            return Err(RequestError::Busy);
        }
        *count += 1;
        Ok(Self {
            registry,
            device_id: device_id.to_owned(),
        })
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut counts = lock(&self.registry.in_flight);
        let empty = match counts.get_mut(&self.device_id) {
            Some(count) => {
                *count -= 1;
                *count == 0
            }
            None => false,
        };
        if empty {
            counts.remove(&self.device_id);
        }
    }
}

/// Removes a timed-out (or disconnected) request from the pending map. Without it, every timeout
/// would leave a sender behind until the channel closed.
pub(super) struct PendingGuard {
    pub(super) pending: Pending,
    pub(super) id: u64,
}

/// Removes a subscription's sink when the subscription is not handed to its caller.
pub(super) struct StreamSubscription<'a> {
    pub(super) streams: &'a Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    pub(super) id: u64,
    pub(super) armed: bool,
}

impl<'a> StreamSubscription<'a> {
    pub(super) fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for StreamSubscription<'_> {
    fn drop(&mut self) {
        if self.armed {
            lock(self.streams).remove(&self.id);
        }
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        lock(&self.pending).remove(&self.id);
    }
}

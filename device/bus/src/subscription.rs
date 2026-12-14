//! A subscriber's cursor: record rows first, then live events, deduplicated by
//! sequence.
//!
//! Split from `lib.rs` by cluster.

use std::sync::Arc;

use tokio::sync::broadcast;

use super::Envelope;

pub struct Subscription {
    pub(super) replay: std::collections::VecDeque<Envelope>,
    pub(super) rx: broadcast::Receiver<Arc<Envelope>>,
    pub(super) last: u64,
}

impl Subscription {
    /// Every event the subscription can hand over right now, without waiting for one more.
    pub fn try_next(&mut self) -> Option<Envelope> {
        if let Some(event) = self.replay.pop_front() {
            self.last = event.seq;
            return Some(event);
        }
        match self.rx.try_recv() {
            Ok(event) => {
                if event.seq <= self.last {
                    return self.try_next();
                }
                self.last = event.seq;
                Some((*event).clone())
            }
            Err(_) => None,
        }
    }

    pub async fn next(&mut self) -> Option<Envelope> {
        if let Some(event) = self.replay.pop_front() {
            self.last = event.seq;
            return Some(event);
        }
        loop {
            match self.rx.recv().await {
                Ok(event) => {
                    if event.seq <= self.last {
                        continue;
                    }
                    self.last = event.seq;
                    return Some((*event).clone());
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

//! The one-way stop token the registry cancels a rule's executor with.
//!
//! Extracted from `forward.rs`; the parent imports `Cancel`, so every
//! `forward::Cancel` use site keeps the same name and behavior.

/// A one-way stop signal: the registry cancels a rule's executor with it.
///
/// **IT IS THIS CRATE'S OWN, not `tokio_util`'s,** because the dependency is not in the tree and one
/// more crate for a boolean would be a poor trade. `watch::Receiver::changed()` is the await, and a
/// sender that is dropped cancels too — which is what makes a forgotten `cancel()` safe rather than
/// a leak.
#[derive(Clone)]
pub(super) struct Cancel {
    tx: tokio::sync::watch::Sender<bool>,
}

impl Cancel {
    /// A live token.
    pub(super) fn new() -> Cancel {
        let (tx, _rx) = tokio::sync::watch::channel(false);
        Cancel { tx }
    }

    /// Stop the executor waiting on this token.
    pub(super) fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    /// Whether stop has already been signalled. A probe that starts after a cancel must not run.
    pub(super) fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolve when the token is cancelled.
    pub(super) async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        // `wait_for` returns immediately when the value is already true, which is what makes a
        // cancel racing a spawn still cancel.
        let _ = rx.wait_for(|stop| *stop).await;
    }
}

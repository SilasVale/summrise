//! The three states of a transaction: working, committed, aborted - exactly three.
//!
//! Split from `txn.rs` by cluster.

/// The three states of a transaction — exactly three.
///
/// `Working` is in flight; `Committed` and `Aborted` are the two endings a caller may declare.
/// There is no `Done`/`Failed`/`Cancelled`: a failure is the device's observation, counted as
/// [`Txn::failures`], and an abort carries its reason instead of a word. A transaction left
/// `Working` is shown as "open — no end recorded" and is never closed by the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TxnState {
    /// In flight: calls may be tagged with it.
    Working,
    /// The caller declared the work done. Reverts nothing.
    Committed,
    /// The caller declared the attempt not achieved, with a reason. Reverts nothing.
    Aborted,
}

impl TxnState {
    /// Whether the transaction has ended (the two endings; `Working` has not).
    pub fn is_ended(self) -> bool {
        !matches!(self, TxnState::Working)
    }
}

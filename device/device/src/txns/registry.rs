//! The registry's model: the constants that bound it, the boot nonce in its ids,
//! and the records, slots and error types it is built from.
//!
//! Split from `txns.rs` by cluster. Fields are `pub(super)` because the registry's
//! operations still live in the parent module; they narrow as those operations move out.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

use summrise_core::{Holder, SessionRef, TaskId, Txn, TxnError, TxnId};

use super::task::Task;

/// A working transaction is idle after 24 hours without an admitted call, failure, or refusal.
pub(crate) const TXN_IDLE_TIMEOUT_MS: i64 = 24 * 60 * 60 * 1000;

/// How often the device checks working transactions for the 24-hour idle cutoff.
pub(crate) const TXN_REAP_INTERVAL_MS: u64 = 5 * 60 * 1000;

/// This boot's short nonce for transaction ids: six lowercase hex characters.
///
/// Minted once, at process start, from the OS random source; the registry never calls a clock.
pub(crate) fn boot_nonce() -> String {
    use rand_core::{OsRng, RngCore};

    let mut bytes = [0u8; 3];
    OsRng.fill_bytes(&mut bytes);
    format!("{:02x}{:02x}{:02x}", bytes[0], bytes[1], bytes[2])
}

/// The records and their two slots. One lock for both, so a begin can never occupy a slot whose
/// record another thread is ending.
#[derive(Default)]
pub(super) struct Inner {
    pub(super) txns: HashMap<TxnId, Txn>,
    /// Ended ids, oldest first: the retention window's order.
    pub(super) ended: VecDeque<TxnId>,
    /// The working session-bound transaction of each session.
    pub(super) sessions: HashMap<SessionRef, TxnId>,
    /// The working device-scope transaction of each holder that has a slot (never `install`).
    pub(super) devices: HashMap<Holder, TxnId>,
    /// Only implicit panel units have a tag; explicit records, even by panel, never do.
    pub(super) panel: HashMap<TxnId, PanelParticipants>,
    /// Last admitted activity for every working record; begin initializes it and ending removes it.
    pub(super) last_used: HashMap<TxnId, i64>,
    /// Live and retained tasks, keyed by their public id; one task is one working transaction.
    pub(super) tasks: HashMap<TaskId, Task>,
    /// Ended task ids, oldest first: the retention window's order.
    pub(super) ended_tasks: VecDeque<TaskId>,
    /// `task.begin` idempotency keys, scoped to the holder that supplied them.
    pub(super) task_keys: HashMap<(Holder, String), super::task_ops::TaskKey>,
    /// Session → task attribution (terminal sessions today; browser targets/runs are later hooks).
    pub(super) task_sessions: HashMap<SessionRef, TaskId>,
    /// The current task of a stateless AI door's holder (the connection-default task of `/mcp/all`).
    pub(super) holder_tasks: HashMap<Holder, TaskId>,
}

#[derive(Default)]
pub(super) struct PanelParticipants {
    pub(super) active: usize,
    pub(super) reason: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PanelAdmissionError {
    SessionMissing,
    Txn(TxnError),
}

/// One reserved request, whose HTTP guard releases it exactly once.
#[derive(Debug)]
pub(crate) struct PanelTxn {
    pub(crate) id: TxnId,
    pub(crate) owned: bool,
}

/// A begin can fail admission or the caller's synchronous goal operation. Keeping that operation's
/// error generic leaves the registry independent of the capability's transport/error vocabulary.
#[derive(Debug)]
pub(crate) enum BeginError<E> {
    Txn(TxnError),
    Goal(E),
}

/// The device's transactions, one registry per process.
///
/// **AN ID IS SCOPED TO ONE BOOT.** The counter restarts with the process, so a bare `txn-1` would
/// name a different transaction after every restart; a row still inside the audit's bounded tail
/// would join the new process's record and print a receipt beside work it never described. The id
/// is `txn-<boot>-<n>`, where `boot` is a short nonce passed in once at process start (never read
/// from a clock here), so an id from a previous boot can never equal one this process mints.
pub(crate) struct TxnRegistry {
    pub(super) boot: String,
    /// The minting device's wire id: the first 16 hex characters prefix every task id.
    pub(super) device_prefix: String,
    pub(super) inner: Mutex<Inner>,
    pub(super) next_id: AtomicU64,
    /// Task ids count from their own sequence so a task id never implies a transaction id.
    pub(super) next_task: AtomicU64,
}

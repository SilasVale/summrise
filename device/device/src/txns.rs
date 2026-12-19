//! The device's transaction registry (decision §3.3): the declared units of work, in memory.
//!
//! A transaction is a **record**, not an atomic operation. The registry owns the ids the device
//! mints, the two scope slots (one working session-bound transaction per session, one working
//! device-scope transaction per caller), the device-wide backstop and the retained endings. The
//! value rules — the text bounds, the author rule, the scope rule — live in `summrise_core::txn`;
//! this module is the collection those rules are applied to, plus the observation counters the
//! device writes as calls come and go.
//!
//! **The device-scope slot is keyed by the [`Holder`].** The direct `/mcp` door is `install`, and
//! every direct client arrives as the same holder, so `install` has **no slot**: a direct client
//! always names its transaction explicitly and may hold several. The console, a token, a grant, a
//! mesh peer and the panel each have a slot, because their ids differ; two tokens are two slots.
//!
//! Explicit transactions end on their author's declaration or device-side idle/session cleanup. The
//! panel's implicit units have a private participant reservation: the last completed panel request
//! declares their ending. A caller that never ends an explicit record leaves it "open — no end
//! recorded" until the idle reaper aborts it.
//! Ended records are kept newest-first up to [`MAX_RETAINED_TXNS`]; the audit is the durable
//! history, so an evicted receipt is still readable there.

// The inline tests below name these; nothing in production does any more.
#[cfg(test)]
use summrise_core::HolderKind;
#[cfg(test)]
use summrise_core::{Goal, Holder, SessionRef, Txn, TxnError, TxnState};

mod goal;
mod lifecycle;
mod panel;
mod reads;
pub(crate) use self::goal::{goal_now, registered_goal};

mod begin;
#[cfg(test)]
pub(crate) use self::goal::AFTER_GOAL_PRESENCE_CHECK;

mod receipt;
pub(crate) use self::receipt::{state_name, Receipt};

mod task;
pub(crate) use self::task::{
    Task, TaskBegin, TaskError, TaskExpiry, TASK_CAPACITY_REASON, TASK_IDLE_REASON,
    TASK_REAP_INTERVAL_MS,
};
pub(crate) use summrise_core::task::{
    TASK_CAPACITY_EVICT_IDLE_MS, TASK_IDLE_MAX_MS, TASK_IDLE_MIN_MS,
};
mod task_ops;
pub(crate) use self::task_ops::{check_task_owner, plan_from_value};

mod registry;
pub(crate) use self::registry::{
    boot_nonce, BeginError, PanelAdmissionError, PanelTxn, TxnRegistry, TXN_IDLE_TIMEOUT_MS,
};

#[cfg(test)]
mod tests;

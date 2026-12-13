//! The declared unit of work (design §2.2): a transaction groups the calls of one intention.
//!
//! A transaction is a **record**, not an atomic operation. `commit` and `abort` are the caller's
//! declarations; they revert nothing. The state is exactly `Working | Committed | Aborted` — there
//! is no declared-outcome enum, because a caller that says "failed" would be declaring a fact it
//! does not own. What happened is the device's observation ([`Txn::calls`], [`Txn::failures`],
//! [`Txn::refusals`]), and the receipt puts that beside the declaration.
//!
//! **Scope.** A transaction is *session-bound* when it acts on a session (`Some(SessionRef)`) and
//! *device-scope* when it acts on the machine (`None`). The two never mix ([`Txn::admits`]): a
//! machine call may not ride a session's transaction, and a session call may not ride the machine's
//! ([`TxnError::ScopeMismatch`]). There is no cross-session transaction — a session-bound
//! transaction carries only its own session's calls ([`TxnError::SessionMismatch`]).
//!
//! **Bounds.** [`MAX_OPEN_TXNS`] is a *chosen* backstop, not a derived count: the per-session and
//! per-caller slots are what bound live work, and the device-wide cap keeps a flood of distinct
//! holders from growing the registry without limit. [`MAX_RETAINED_TXNS`] is what the device keeps
//! of the ended ones. The collections that count to those caps live with the registry that holds
//! the transactions; this module owns the values and the rules that answer them.

use std::fmt;

use crate::session::{Goal, Holder, HolderKind};

mod bounds;
#[allow(unused_imports)] // record.rs names the text helpers through the parent
use self::bounds::{bounded_text, bounded_work_session};
pub use self::bounds::{may_begin, may_end};

mod record;
pub use self::record::Txn;

mod limits;
pub use self::limits::{
    MAX_OPEN_TXNS, MAX_RETAINED_TXNS, TXN_PURPOSE_MAX_CHARS, TXN_REASON_MAX_CHARS,
};

mod state;
pub use self::state::TxnState;

mod error;
pub use self::error::TxnError;

mod ids;
pub use self::ids::{SessionRef, TxnId, WorkSessionId};

#[cfg(test)]
mod tests;

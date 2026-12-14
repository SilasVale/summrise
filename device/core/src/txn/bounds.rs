//! The slot rules and the text bounds a transaction's fields answer to.
//!
//! Split from `txn.rs` by cluster.

use crate::session::{Holder, HolderKind};

use super::{Txn, TxnError, WorkSessionId};

/// Whether a begin may have its slot.
///
/// `slot` is the working transaction already occupying it: the named session's working transaction
/// for a session-bound begin, or the caller's own working device-scope transaction for a
/// device-scope one. One working transaction per slot, so a second begin is
/// [`TxnError::AlreadyOpen`] — it never replaces the open one, because that record's author and
/// counters are facts. A slot holding an ended record is not an occupant: the device moves the id
/// out of the slot when it ends, and this accepts the move if it is asked early.
pub fn may_begin(slot: Option<&Txn>) -> Result<(), TxnError> {
    match slot {
        Some(txn) if txn.is_working() => Err(TxnError::AlreadyOpen),
        _ => Ok(()),
    }
}

/// Only the transaction's author, or an Owner door (`install`, `panel`), may end it.
///
/// An Owner door may end anyone's transaction because it is the device's own operator (the direct
/// `/mcp` door is `install`); no other holder may, so a client token cannot close another client's
/// work, and the counters cannot be rewritten by someone who did not declare the transaction.
pub fn may_end(txn: &Txn, by: &Holder) -> bool {
    txn.by == *by || matches!(by.kind, HolderKind::Install | HolderKind::Panel)
}

/// The text a transaction may carry: trimmed, one line, 1..=`cap` characters.
///
/// [`TxnError::TooManyText`] is the only text refusal this vocabulary has (the error set is the
/// contract's), so an empty or multi-line purpose or reason is refused with it too: a purpose that
/// is not one line is not a smaller purpose, it is not a purpose. `txn.begin`'s declaration refuses
/// the same shapes as `arguments` before this runs; this is what the value itself guarantees.
pub(super) fn bounded_text(text: &str, cap: usize) -> Result<&str, TxnError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > cap || text.chars().any(char::is_control) {
        return Err(TxnError::TooManyText);
    }
    Ok(text)
}

/// A work session id must actually name work: an empty value is not a hidden `None`.
pub(super) fn bounded_work_session(id: &WorkSessionId) -> Result<(), TxnError> {
    if id.as_str().is_empty() {
        return Err(TxnError::TooManyText);
    }
    Ok(())
}

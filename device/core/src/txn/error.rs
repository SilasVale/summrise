//! Why a transaction move was refused, and the sentence a client reads.
//!
//! Split from `txn.rs` by cluster.

use std::fmt;

use super::{TXN_PURPOSE_MAX_CHARS, TXN_REASON_MAX_CHARS};

/// Why a transaction move was refused.
///
/// Each variant is a refusal the device can hand to a client: the value layer decides it, the
/// device only renders the sentence. `Unknown` and `TooManyOpen` are decided by the registry that
/// holds the transactions; the rest are decided here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxnError {
    /// No transaction with that id is open on this device.
    Unknown,
    /// The transaction has already ended.
    Ended,
    /// The caller may not end this transaction: only its author or an Owner door may.
    NotAuthor,
    /// A transaction is already working in that slot; it is never replaced.
    AlreadyOpen,
    /// The transaction belongs to another session: there is no cross-session transaction.
    SessionMismatch,
    /// A client credential (a token, a grant or a mesh peer) may not open a transaction outside a
    /// session. The console's operator, the device's panel and the install door keep device-scope
    /// begins, because they are the machine's own surfaces.
    SessionRequired,
    /// A session-bound call reached a device-scope transaction, or the reverse.
    ScopeMismatch,
    /// The device-wide backstop is reached.
    TooManyOpen,
    /// A purpose or reason is not one line within its cap.
    TooManyText,
}

impl fmt::Display for TxnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TxnError::Unknown => write!(
                f,
                "no transaction with that id is open on this device; if the machine restarted, its \
                 transactions were reset — begin a new transaction"
            ),
            TxnError::Ended => write!(
                f,
                "that transaction has ended; begin a new one with `txn.begin {{session, purpose}}` \
                 (or `txn.begin {{purpose}}` on the machine)"
            ),
            TxnError::NotAuthor => write!(
                f,
                "only the transaction's author (or an Owner door) may end it; a transaction belongs \
                 to the holder that began it — begin your own with `txn.begin`"
            ),
            TxnError::AlreadyOpen => write!(
                f,
                "a transaction is already open for that scope; end it with `txn.commit`/`txn.abort` \
                 first, or pass that `txn` id on the calls that ride it"
            ),
            TxnError::SessionMismatch => write!(
                f,
                "that transaction belongs to another session; pass the transaction of the session \
                 this call names, or begin one with `txn.begin {{session, purpose}}`"
            ),
            TxnError::SessionRequired => write!(
                f,
                "a client must work inside a session: create one with `terminal.create`, then \
                 `txn.begin {{session, purpose}}` and pass `txn` on the calls that name no session; \
                 if the machine restarted, its sessions and transactions were reset — create a new \
                 session and transaction"
            ),
            TxnError::ScopeMismatch => write!(
                f,
                "a session-bound call needs a session-bound transaction, and a machine call needs \
                 a device-scope one"
            ),
            TxnError::TooManyOpen => {
                write!(
                    f,
                    "too many transactions are open on this device; end one first"
                )
            }
            TxnError::TooManyText => write!(
                f,
                "a purpose is one line of at most {TXN_PURPOSE_MAX_CHARS} characters and a reason \
                 one line of at most {TXN_REASON_MAX_CHARS}"
            ),
        }
    }
}

impl std::error::Error for TxnError {}

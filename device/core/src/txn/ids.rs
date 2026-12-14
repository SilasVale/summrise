//! The transaction's id newtypes: a session reference, a work-session id and a
//! transaction id, each a closed string with its own type.
//!
//! Split from `txn.rs` by cluster.

use std::fmt;

/// A session, as this crate sees it: the id, and nothing else.
///
/// A newtype of its own, because `summrise-core` must not import the device's `SessionId`: the rule
/// "a transaction belongs to one session" has to be expressible here, in values, and the device's
/// type lives in the crate that owns the PTY. Absence is `None` on [`Txn::session`], never an empty
/// reference, so the type never has to carry a null.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionRef(String);

impl SessionRef {
    /// The reference a device's session id names.
    pub fn new(id: impl Into<String>) -> SessionRef {
        SessionRef(id.into().trim().to_owned())
    }

    /// The id, as the device minted it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The stable identity of device-scope work, as the device minted it (`work-<boot>-<n>`).
///
/// Its own type, with the same closed-string discipline as [`SessionRef`], because a work session
/// is neither a terminal session nor a transaction: the panel may name one to select work that has
/// no terminal, but a client cannot mint one by guessing a string. The device creates it when a
/// transaction begins with no terminal session; absence is `None` on [`Txn::work_session`], never an
/// empty reference.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkSessionId(String);

impl WorkSessionId {
    /// The id the device minted for a unit of device-scope work.
    pub fn new(id: impl Into<String>) -> WorkSessionId {
        WorkSessionId(id.into().trim().to_owned())
    }

    /// The id, exactly as the device minted it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A transaction's id, as the device minted it (`txn-<n>`).
///
/// Its own type for the same reason as [`SessionRef`]: a string that is a transaction would
/// otherwise be indistinguishable from a string that is a session, and the gates' refusals name the
/// difference.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxnId(String);

impl TxnId {
    /// The id the device minted for a transaction.
    pub fn new(id: impl Into<String>) -> TxnId {
        TxnId(id.into().trim().to_owned())
    }

    /// The id as it appears on the wire and in the audit.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TxnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

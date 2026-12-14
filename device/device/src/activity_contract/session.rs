//! Proven Session attribution: the source-field traits and the row helper.
//!
//! Extracted from the parent `activity_contract` module; the parent re-exports
//! them, so every existing path is unchanged.

use super::{AuditLineV1, TxnFactV1};

/// The transaction and Terminal-argument fields used for proven Session attribution.
pub(crate) trait SessionAttributionLine {
    fn tool(&self) -> Option<&str>;
    fn txn(&self) -> Option<&str>;
    fn args(&self) -> Option<&str>;
}

/// The transaction fields used for proven Session attribution.
pub(crate) trait SessionAttributionTxn {
    fn id(&self) -> &str;
    fn session(&self) -> Option<&str>;
    /// A device-scope transaction's stable work-session id, when it has one.
    fn work_session(&self) -> Option<&str>;
}

impl SessionAttributionLine for AuditLineV1 {
    fn tool(&self) -> Option<&str> {
        self.tool.as_deref()
    }

    fn txn(&self) -> Option<&str> {
        self.txn.as_deref()
    }

    fn args(&self) -> Option<&str> {
        self.args.as_deref()
    }
}

impl SessionAttributionTxn for TxnFactV1 {
    fn id(&self) -> &str {
        &self.id
    }

    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    fn work_session(&self) -> Option<&str> {
        self.work_session.as_deref()
    }
}

/// The Session an audit row worked on, from its transaction or a Terminal argument.
pub(crate) fn session_for_row<L: SessionAttributionLine, T: SessionAttributionTxn>(
    line: &L,
    txns: &[T],
) -> Option<String> {
    let tool = line.tool()?;
    if tool.starts_with("txn.") {
        return None;
    }
    if let Some(session) = line
        .txn()
        .filter(|txn| !txn.is_empty())
        .and_then(|id| txns.iter().find(|txn| txn.id() == id))
        .and_then(|txn| txn.session().or_else(|| txn.work_session()))
        .filter(|session| !session.is_empty())
    {
        return Some(session.to_owned());
    }
    if !tool.starts_with("terminal.") {
        return None;
    }
    line.args()?
        .split_whitespace()
        .find_map(|part| part.strip_prefix("session="))
        .filter(|session| !session.is_empty())
        .map(str::to_owned)
}

//! The audit-row helpers: the recorded path a write row touched, and the Session an audit row
//! worked on, expressed through the activity contract's attribution traits.

use crate::activity_contract;
use crate::panel::TxnFact;

/// The normalized relative path a `files.write` row worked on, lifted only from that row's
/// recorded `path=` argument. A row with no path gets **no** diff control rather than a button that
/// would ask the endpoint for the workspace root. Only normal components survive, joined with `/`
/// on every host — the same normalization the Files API echoes, so the button names exactly the key
/// the loopback diff endpoint expects.
#[cfg(test)]
pub(crate) fn diff_path_from_args(args: &str) -> Option<String> {
    let raw = args
        .split_whitespace()
        .find_map(|part| part.strip_prefix("path="))?;
    let normalized = std::path::Path::new(raw)
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    (!normalized.is_empty()).then_some(normalized)
}

/// The Session an audit row worked on, from its transaction or a Terminal argument.
///
/// Transaction declarations never stand in for an operation. A transaction id resolves only
/// through the supplied facts; Browser and Files calls therefore keep their recorded Session
/// without guessing from command text. Only Terminal tools may fall back to `session=<id>`.
pub(crate) fn session_for_row(line: &serde_json::Value, txns: &[TxnFact]) -> Option<String> {
    activity_contract::session_for_row(line, txns)
}

impl activity_contract::SessionAttributionLine for serde_json::Value {
    fn tool(&self) -> Option<&str> {
        self.get("tool").and_then(serde_json::Value::as_str)
    }

    fn txn(&self) -> Option<&str> {
        self.get("txn").and_then(serde_json::Value::as_str)
    }

    fn args(&self) -> Option<&str> {
        self.get("args").and_then(serde_json::Value::as_str)
    }
}

impl activity_contract::SessionAttributionTxn for TxnFact {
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

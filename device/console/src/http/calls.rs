//! The call vocabulary the audit writer names: the facts one audit line carries and the consent
//! detail a grant or a token records.
//!
//! Split from `http.rs` as one contiguous section. The live-call types and the running-call guard
//! retired with the console MCP proxy and terminal stream (S5 P3).

use super::*;

/// The facts one audit line names. One shape, named at the call site: the `Option`s are different
/// facts, not interchangeable positionals. `caller` is present only on a line a proxied call wrote.
pub(crate) struct AuditFacts<'a> {
    pub(crate) kind: &'static str,
    pub(crate) device_id: Option<&'a str>,
    pub(crate) status: StatusCode,
    pub(crate) detail: Option<&'a str>,
    pub(crate) tool: Option<&'a str>,
    pub(crate) token_id: Option<&'a str>,
    pub(crate) caller: Option<Caller>,
    /// The `trace.call` of the exchange this line records, when the line is one.
    pub(crate) trace: Option<&'a str>,
    /// The transaction the call rode, when the console attached one.
    pub(crate) txn: Option<&'a str>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    pub(crate) machine_seq: Option<u64>,
}

/// The consent the operator gave, as the audit's fixed pair of strings for a grant or a token.
pub(crate) fn consent_detail(allow_destructive: bool) -> &'static str {
    if allow_destructive {
        "allow_destructive=true"
    } else {
        "allow_destructive=false"
    }
}

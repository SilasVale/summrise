//! The call vocabulary: the facts one audit line names, what a call carries, and the guards that
//! mark a call live and release it when it ends.
//!
//! Split from `http.rs` as one contiguous section. The items are pub(crate) because every route
//! module names them through the parent's re-export.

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
    /// The `trace.call` of the proxied exchange this line records, when the line is one.
    ///
    /// It joins the console's line to the device journal's `call.started`/`call.finished|denied`
    /// pair, which share it. An operator action (a grant, a token, a sign-in) proxied nothing, so
    /// it has none.
    pub(crate) trace: Option<&'a str>,
    /// The transaction the call rode, when the console attached one; absent for an exempt call, a
    /// client's own call, or a device that records no transactions.
    pub(crate) txn: Option<&'a str>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    pub(crate) machine_seq: Option<u64>,
}

/// Who a proxied call belongs to, and the permanent token record that proved it, when one did.
///
/// The two facts travel together because both describe the caller and both go on every line and
/// event the exchange writes. `token_id` is `None` for the operator's session and for a grant, so
/// `caller` is what tells those two apart: the operator page's `/mcp` is the console's own call, a
/// grant on `/mcp/:id` is a client's.
#[derive(Clone, Copy)]
pub(crate) struct CallIdentity<'a> {
    pub(crate) caller: Caller,
    pub(crate) token_id: Option<&'a str>,
    /// True when the console's own poller made the call rather than a person. A poll's successful
    /// read of a pollable tool is not recorded at all; its failure is a `poll` line, and no part of
    /// it reaches the live stream. Only the operator's `/mcp` route and the terminal stream can set
    /// it; an AI client's routes always pass `false`.
    pub(crate) poll: bool,
    /// True only for a call the console made on a human's behalf — the operator's own page, the
    /// terminal stream, the journal reads. A client token's call is the device's gate to meet, so
    /// the console forwards it untouched.
    pub(crate) auto_txn: bool,
}

/// One proxied call, as the live stream describes it.
///
/// `detail` is the failure sentence the evidence panel shows — the device's own message, or the
/// console's reason for giving up — and `ok` is not the status: a device's JSON-RPC error is HTTP
/// 200 and still a refusal. The audit line keeps only the numeric code; this is what a person reads.
/// `token_id` is the same record id the audit line carries: the live event is the newest copy of a
/// line, so dropping the token here would make the merge show a tokenless row over a named one.
/// `trace` travels for the same reason: it is the one value that joins the row to the machine's
/// journal `call.*` pair, and the page reads the live copy first.
pub(crate) struct LiveCall<'a> {
    pub(crate) device_id: Option<&'a str>,
    pub(crate) tool: Option<&'a str>,
    pub(crate) sentence: &'a str,
    pub(crate) status: StatusCode,
    pub(crate) ok: bool,
    pub(crate) detail: &'a str,
    pub(crate) ms: u64,
    pub(crate) evidence: Option<Value>,
    pub(crate) caller: Caller,
    pub(crate) token_id: Option<&'a str>,
    /// The `trace.call` this exchange is known by, on the frame, the audit line and the journal.
    pub(crate) trace: Option<&'a str>,
    /// The transaction the call rode, so the page groups it from the row and never from a guess.
    pub(crate) txn: Option<&'a str>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    pub(crate) machine_seq: Option<u64>,
    /// The device's run verdict: closed names only, and only for a `runs.exec` answer. `ok` stays
    /// the transport fact; the page decides which of the two draws the row.
    pub(crate) error_kind: Option<&'static str>,
    pub(crate) outcome: Option<&'static str>,
}

/// A running call, cleared when the proxy stops waiting.
///
/// `Drop` is the point: an answer, a timeout, a refusal after the frame left, and a client that
/// disconnected mid-wait all clear the announcement the same way, so no exit can leave a phantom.
/// Publishing is a broadcast, which is safe from a destructor.
pub(crate) struct RunningCall<'a> {
    pub(crate) app: &'a Inner,
    pub(crate) id: String,
}

impl Drop for RunningCall<'_> {
    fn drop(&mut self) {
        self.app.finish_call(&self.id);
    }
}

/// The consent the operator gave, as the audit's fixed pair of strings for a grant or a token.
pub(crate) fn consent_detail(allow_destructive: bool) -> &'static str {
    if allow_destructive {
        "allow_destructive=true"
    } else {
        "allow_destructive=false"
    }
}

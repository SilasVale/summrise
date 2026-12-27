//! The transaction policy of the tool surface: the working-transaction argument, the policy a
//! tool carries, the bootstrap/exempt/control-plane lists, and the two readings the gate makes.
//!
//! Split from `registry.rs` (first cut). `super::*` brings the parent imports and the table.

use super::*;

/// The argument a call names its transaction with, when it overrides inheritance.
///
/// A call that names no session inherits the caller's working device-scope transaction, and a call
/// that names a session inherits that session's; an explicit `txn` argument wins over both. The
/// spelling is one constant so the gate and the tool declarations cannot drift apart.
pub const WORKING_TXN_ARG: &str = "txn";

/// What a tool needs before the device will run it (decision §3.3).
///
/// Exactly one policy per tool, and the policy is a value rather than a rendering rule: the gate
/// reads [`txn_policy`] and nothing else decides whether a call needs a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxnPolicy {
    /// No transaction is required, because the call is what makes one possible (`terminal.create`).
    /// Audited `txn: none` with a `bootstrap` marker.
    Bootstrap,
    /// No transaction needed: the device's own transaction tools, the goal claim and the read-only
    /// catalogue. Audited `txn: none`. **Not "read-only":** `txn.begin`, `txn.commit`,
    /// `txn.abort` and `terminal.goal` write records or claims; they are exempt because a
    /// transaction cannot require a transaction, and because the claim belongs to the session.
    ExemptRead,
    /// A working transaction of the right scope is required; the gate refuses `txn_required`.
    Required,
}

/// The tools that make a transaction possible: one tool, and it is why the gate can exist.
pub const BOOTSTRAP_TXNS: &[&str] = &["terminal.create"];

/// The tools that need no transaction: the device's own transaction tools, the goal claim, the
/// read-only catalogue and the Task API, twenty-five over the 64-tool surface.
///
/// **The exemption is not "read-only".** `txn.begin` opens the record, `txn.commit` and
/// `txn.abort` close it, and `terminal.goal` writes a claim; they are exempt because a transaction
/// cannot be required to open a transaction, and because a goal belongs to its session rather than
/// to a unit of work. `task.begin`/`task.update`/`task.end` open and write a task, and
/// `task.status`/`task.list` read them; a task is how a client gets a working context, so the
/// Task API cannot require one (and stays subject to a token's `tools` list: it is not in
/// [`CONTROL_PLANE_TXNS`]). Everything else — including `browser.open`, `runs.exec` and
/// `plugins.logs` — needs a working transaction.
pub const EXEMPT_READ_TXNS: &[&str] = &[
    "txn.begin",
    "txn.commit",
    "txn.abort",
    "task.begin",
    "task.update",
    "task.end",
    "task.status",
    "task.list",
    "terminal.list",
    "terminal.goal",
    "state.get",
    "host.facts",
    "browser.list",
    "monitor.list",
    "monitor.status",
    "forward.list",
    "plugins.list",
    "plugins.inspect",
    "runs.list",
    "runs.get",
    "runs.status",
    "system.process_list",
    "journal.get",
    "journal.read",
    "journal.day",
];

/// The three transaction verbs: the protocol's control plane, never withheld by a tool list.
///
/// The gate groups work, so a credential minted before `txn.*` existed cannot be asked to name the
/// tools that open and close the group. Every allowlist checkpoint admits these three
/// unconditionally ([`control_plane`]) while expiry, revocation, device binding and every other
/// tool stay exactly as strict.
pub const CONTROL_PLANE_TXNS: &[&str] = &["txn.begin", "txn.commit", "txn.abort"];

/// The session-free, read-only **ambient** set: a bare AI call to one of these needs no task and
/// must not leave a running auto task behind. It is a curated subset of [`EXEMPT_READ_TXNS`]:
/// every name is an advertised read that takes no session/transaction and creates nothing (not
/// `txn.*`, not `task.begin`/`update`/`end`, not `terminal.create`, not a write or browser action).
///
/// `task.list`/`task.status` are listed for completeness even though the task tools never
/// auto-create one; `terminal.list`/`browser.list`/`monitor.*`/`forward.list`/`system.process_list`
/// and the journal reads are the other session-free reads the AI profile exposes.
pub const AMBIENT_READ_TXNS: &[&str] = &[
    "task.list",
    "task.status",
    "state.get",
    "host.facts",
    "runs.list",
    "runs.get",
    "runs.status",
    "plugins.list",
    "plugins.inspect",
    "terminal.list",
    "browser.list",
    "monitor.list",
    "monitor.status",
    "forward.list",
    "system.process_list",
    "journal.get",
    "journal.read",
    "journal.day",
];

/// Whether `name` belongs to the session-free read-only ambient set (A6): a bare call to it
/// leaves no running auto task. Unknown names are never ambient.
pub fn ambient_read(name: &str) -> bool {
    AMBIENT_READ_TXNS.contains(&name)
}

/// Whether `name` is one of the protocol's control-plane verbs.
///
/// The one rule every allowlist checkpoint reads for the exemption: a credential's `tools` list
/// grants capabilities, and these three are not a capability — they are how the protocol groups
/// work, so a list that predates them still admits them.
pub fn control_plane(name: &str) -> bool {
    CONTROL_PLANE_TXNS.contains(&name)
}

/// The transaction policy of `name`, or `None` when the registry does not declare it.
///
/// The default is [`TxnPolicy::Required`], and that direction is deliberate: a tool added without a
/// row in either list is gated, so forgetting a row can never open the gate. A name that is not a
/// tool is `None`, and every caller treats `None` as a denial rather than as exempt.
pub fn txn_policy(name: &str) -> Option<TxnPolicy> {
    tool(name)?;
    if BOOTSTRAP_TXNS.contains(&name) {
        Some(TxnPolicy::Bootstrap)
    } else if EXEMPT_READ_TXNS.contains(&name) {
        Some(TxnPolicy::ExemptRead)
    } else {
        Some(TxnPolicy::Required)
    }
}

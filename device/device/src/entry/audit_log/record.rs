//! The hub audit index's row shape: the console's `Entry`/`Caller` ported verbatim.
//!
//! One line per authenticated action or call. The field set is closed and carries **no payload
//! body**: `tool` is the JSON-RPC tool name (never its arguments), `token_id` the permanent-token
//! record id (never its secret), `trace` the 32-hex join key shared with the ingress row and the
//! target's audit pair, `actor` the verified principal's bounded label when one exists. `caller`
//! is the audience of a proxied call, not a second token id.
//!
//! The hub writes three row families through [`super::AuditLog`]: M3b's control actions
//! (`enroll`, `register`, `grant`, `token`, `token_revoke`, `auth`, `workspace.*`, `member.*`,
//! `mesh`, `denied`), entry auth rows and S4's MCP doors (`mcp`, `denied`). It writes no `poll`,
//! no `device` channel boundary and no `entry_route` row: those mechanisms are retired (R1) and
//! the ingress row lives in `events.jsonl`.

use serde::Serialize;

/// The hub audit index's retention budget: the rows' JSON bytes.
pub(crate) const AUDIT_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Who made a call the hub proxied or admitted.
///
/// The door is the fact: `/mcp` is the operator's own page, `/mcp/:id` and `/mcp/all` are an AI
/// client that presented a grant or a token. It is deliberately not derived from `token_id`: a
/// grant carries no token record and the operator's `/mcp` carries none either.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Caller {
    /// The hub's own page through `/mcp`.
    Console,
    /// An AI client holding a grant or a permanent token.
    Client,
}

/// One audit line, the console's stored shape row for row.
///
/// The absence of a body field is the design: the struct cannot carry one even by accident.
#[derive(Serialize)]
pub(crate) struct Entry<'a> {
    /// The hub's clock when the action finished, in Unix milliseconds.
    pub(crate) ts_ms: u64,
    /// `enroll`, `register`, `grant`, `token`, `token_revoke`, `auth`, `mcp`, `denied`,
    /// `workspace.*`, `member.*`, ...
    pub(crate) kind: &'static str,
    /// The device the action names, in canonical lowercase hex, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) device_id: Option<&'a str>,
    /// The hub's outcome code: the status a refusal produced, `200` for an answer, or `424` for a
    /// tool-level failure carried inside a 200 result.
    pub(crate) status: u16,
    /// Why, for a refusal, a device error or a tool-level failure: a short reason, never a body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<&'a str>,
    /// The tool a `tools/call` named. The name is an authorization fact; the arguments are a body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<&'a str>,
    /// The transaction the call rode, when one was attached. Absent where there is none — never
    /// invented.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) txn: Option<&'a str>,
    /// The permanent token record that authenticated this call, by id — never the secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) token_id: Option<&'a str>,
    /// The audience of a proxied call. Absent on operator actions and on older lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) caller: Option<Caller>,
    /// The machine journal sequence of a call's outcome half, when one is known. Absent when not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) machine_seq: Option<u64>,
    /// The 32-hex trace joining this line to the ingress row and the target's audit pair.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) trace: Option<&'a str>,
    /// The verified principal's bounded label, when the action had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) actor: Option<&'a str>,
}

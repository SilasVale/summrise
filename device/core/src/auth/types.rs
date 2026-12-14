//! The values a decision is made of: the tool call, the subject and transport,
//! the grant, the approval state and the context that carries them.
//!
//! Split from `auth.rs` by cluster.

use super::pattern_matches;

/// A tool a caller wants to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    /// The tool's stable name, as the capability registry spells it (`terminal.create`).
    pub name: String,
    /// Whether the tool does something a later read cannot undo.
    ///
    /// The capability registry declares this per tool (design §4.5); it is data here and is never
    /// inferred from the name.
    pub destructive: bool,
}

impl ToolCall {
    /// A call to `name`; `destructive` comes from the registry.
    pub fn new(name: impl Into<String>, destructive: bool) -> Self {
        Self {
            name: name.into(),
            destructive,
        }
    }
}

/// The caller's identity, as the device established it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    /// The owner, reachable only with the install token (design §9.1, §14).
    ///
    /// Loopback is never this: on Windows every process of every user can open a loopback socket.
    Owner,
    /// A device key issued to a client.
    Key {
        /// The key's id, for audit and for revoking the right key.
        id: String,
        /// The scopes the console recorded with the key.
        ///
        /// Carried so the console and audit can render them; the four rules of [`authorize`] do not
        /// consult them, because the grant is the permission. A scope that should restrict a call
        /// belongs in the grant's `tool_patterns`, where one function reads it.
        scopes: Vec<String>,
    },
    /// Nobody in particular.
    Anonymous,
}

/// How the request reached the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A socket on this machine — a transport, never an identity.
    Loopback,
    /// The self-hosted relay (or a direct mesh peer path).
    Relay,
    /// The operator's console.
    Console,
}

/// A permission the owner issued, possibly to a remote client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// The tool names the grant covers.
    ///
    /// `*` matches any run of characters; every other byte is literal. `terminal.*` therefore
    /// covers `terminal.create` but not `terminalx.pty`. The list grants capabilities; an empty
    /// list grants none, and the three `txn.*` control-plane verbs are always admitted.
    pub tool_patterns: Vec<String>,
    /// Unix milliseconds after which the grant is dead.
    pub expires_at_ms: i64,
    /// Whether destructive calls are covered without asking the owner each time.
    pub auto_for_destructive: bool,
}

/// Whether a credential's tool list permits `tool` — the one rule every allowlist checkpoint reads.
///
/// The three control-plane verbs are never withheld: the gate groups work, and a credential minted
/// before `txn.*` existed cannot be asked to name it. Everything else is the list's to grant.
pub fn permits(patterns: &[String], tool: &str) -> bool {
    crate::registry::control_plane(tool)
        || patterns
            .iter()
            .any(|pattern| pattern_matches(pattern, tool))
}

impl Grant {
    /// Whether this grant covers `tool`.
    pub fn covers(&self, tool: &ToolCall) -> bool {
        permits(&self.tool_patterns, &tool.name)
    }

    /// Whether `now_ms` is at or past the grant's expiry.
    ///
    /// The `exp` reading: a grant is valid strictly before `expires_at_ms`, so the boundary instant
    /// belongs to the expired side. An off-by-one here is a grant that outlives its stated life.
    pub fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
    }
}

/// The decision's view of the console's signed grant.
///
/// The signed wire type is [`crate::grant::Grant`]: it carries the device it is for and a `u64`
/// expiry because that is what the console signs. Authorization needs neither the device id (the
/// channel already proved which device this is) nor a value wider than its clock. It does inherit
/// the signature's destructive consent: `allow_destructive` is the operator's standing answer, and
/// a grant that does not carry it becomes an `Ask`, never an `Allow`. The conversion is deliberately
/// one-way: a policy grant cannot be re-signed into someone else's facts.
impl From<&crate::grant::Grant> for Grant {
    fn from(signed: &crate::grant::Grant) -> Self {
        Self {
            tool_patterns: signed.tools.clone(),
            expires_at_ms: i64::try_from(signed.expires_at_ms).unwrap_or(i64::MAX),
            auto_for_destructive: signed.allow_destructive,
        }
    }
}

/// Whether a human has answered the question a destructive call raises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalState {
    /// No approval flow is in play.
    NotRequired,
    /// An approval has been requested and is unanswered.
    Pending,
    /// A human approved at `at_ms`.
    ///
    /// The instant is carried for the audit trail and for rendering; the decision only needs to
    /// know that the question was answered, because `Ctx` has no request timestamp to compare it
    /// with.
    Granted { at_ms: i64 },
}

/// Everything a decision depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ctx<'a> {
    /// Who is calling.
    pub subject: Subject,
    /// The grant presented with the call, if any.
    pub grant: Option<&'a Grant>,
    /// How the call arrived.
    pub transport: Transport,
    /// Whether a human has answered for this call.
    pub approval: ApprovalState,
    /// The decision's clock, in Unix milliseconds.
    pub now_ms: i64,
}

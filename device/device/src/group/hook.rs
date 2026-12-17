//! The group MCP hook: the seam `group-mcp` implements to route a member's tool call to a
//! target machine and return the JSON-RPC response.
//!
//! The group host validates the `mcp` op's params, resolves the caller's role and hands the hook
//! one [`GroupMcpCall`]. The hook owns fleet-token validation (local `/mcp/all` forwards), the
//! target route (`device`), the JSON-RPC dispatch, and the hub/device call audit (dual audit);
//! the host writes no call row for `mcp`. Until a hook is wired, the host answers
//! `mcp_unavailable`.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use super::proto::GroupError;
use super::store::GroupRole;

/// One group MCP call as the host hands it to the hook.
///
/// The `Debug` implementation redacts `fleet_token`: the bearer must never appear in a log line,
/// an error or a panic message.
#[derive(Clone)]
pub struct GroupMcpCall {
    /// The mesh-authenticated peer id of the caller (the host peer id for a local admin call).
    pub caller_peer_id: String,
    /// The caller's group role (always `Member` or `Admin`; membership was checked by the host).
    pub caller_role: GroupRole,
    /// `true` when the call came through the host's own local page (`handle_local_admin`).
    pub local: bool,
    /// The target named by the call's `device` param: a wire id or a unique group device name.
    /// Required for a page call (`page == true`); absent for an AI-client `/mcp/all` forward,
    /// whose target is chosen by the request's `params.arguments.device`/token scope.
    pub device: Option<String>,
    /// The fleet token for an AI-client `/mcp/all` forward (`page == false`); never present for
    /// a page call (`page == true`). Never log or audit this value.
    pub fleet_token: Option<String>,
    /// `true` for a page remote-machine call (member authority, no AI token); `false` for a
    /// local `/mcp/all` gateway forward that must validate `fleet_token`.
    pub page: bool,
    /// The JSON-RPC request object.
    pub request: Value,
}

impl std::fmt::Debug for GroupMcpCall {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GroupMcpCall")
            .field("caller_peer_id", &self.caller_peer_id)
            .field("caller_role", &self.caller_role)
            .field("local", &self.local)
            .field("device", &self.device)
            .field(
                "fleet_token",
                &self.fleet_token.as_ref().map(|_| "<redacted>"),
            )
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

/// The boxed future a [`GroupMcpHook`] answers with.
pub type GroupMcpFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, GroupError>> + Send + 'a>>;

/// The group-MCP seam. Implemented by the group-mcp slice; wired with
/// [`super::GroupHost::with_mcp_hook`].
pub trait GroupMcpHook: Send + Sync {
    /// Route one group MCP call and answer the JSON-RPC response body (or a group error for a
    /// pre-dispatch refusal, e.g. a bad fleet token or an unreachable target).
    fn call<'a>(&'a self, call: GroupMcpCall) -> GroupMcpFuture<'a>;
}

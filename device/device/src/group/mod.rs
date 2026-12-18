//! The group core (slice 2a): a self-hosted group's protocol, store, role admission, control
//! adapter and MCP hook over the existing mesh, control and audit surfaces.
//!
//! The group is the operator's workspace under their own roof: one group host (the hub role)
//! that owns membership, roles, tokens, epoch custody, audit and presence, and member devices
//! that reach it as a mesh peer by its peer id. This module is the seam the mesh (slice 2b),
//! local proxy (slice 2c) and group MCP (slice 2d) slices build on:
//!
//! - [`proto`] — the one request/answer envelope `{"group":{"op","params","id"}}` →
//!   `{"group":{"ok","op","id","result"|"error"}}`, the op table and the stable error codes.
//! - [`store`] — `<hub data>/control/group.json`: atomic 0600, hashed single-use join/pair
//!   codes, roles, presence and the idempotent migration from the control workspace's devices.
//! - [`adapter`] — the in-process driver for the hub's real control router: a constructed
//!   `VerifiedPrincipal` + `oneshot`, preserving the handlers' own role gates and audit rows.
//! - [`host`] — [`GroupHost`]: admission by mesh-authenticated peer id, the group ops, the
//!   merged fleet/presence view and the host's own audit rows.
//! - [`hook`] — [`GroupMcpHook`]: the seam the group-MCP slice implements to route a member's
//!   tool call and return the JSON-RPC response.
//!
//! The host never trusts a frame's claim of identity or role: a mesh peer is authorized only by
//! the peer id the channel handshake authenticated, and the hub's own local page is dispatched
//! through [`GroupHost::handle_local_admin`] as the local operator. AI tokens are never accepted
//! as page authority; a member's page remote call uses the member role, and an AI-client
//! `/mcp/all` forward must present a fleet token that the MCP hook validates.

mod adapter;
/// Direct one-hop group MCP and group-scope audit (slice 3).
pub mod direct_mcp;
/// Hostless group state core (slice 1; not yet wired into the runtime).
pub mod fence;
pub mod hook;
pub mod host;
/// Hostless membership and peer transport (slice 2).
pub mod hostless;
/// Slice 5 migration and recovery-anchor tooling (offline one-shots; not wired into boot).
pub mod migration;
pub mod proto;
pub mod store;

#[cfg(test)]
pub use hook::{GroupMcpCall, GroupMcpFuture, GroupMcpHook};
pub use host::GroupHost;
#[cfg(test)]
pub use host::GroupHostError;
pub use proto::{codes, is_group_frame};
#[cfg(test)]
pub use proto::{failure, request, success, GroupError, GroupOp};

#[cfg(test)]
mod tests;

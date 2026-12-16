//! The resolver: one versioned or legacy service spelling -> bounded online holders in one workspace.
//!
//! This is a library seam (P4's router role stays dormant), not a new HTTP door: `/mcp/all` keeps
//! its own resolution and is unchanged. The wire types live in `summrise_protocol::resolve` (P4-1);
//! this module is their first caller and adds no parallel schema.
//!
//! P4-2 adds [`route`] on top of [`resolve`]: the same holders and allow-list, plus the workspace
//! profile's one answer for the one device they leave, and a closed decision set the MCP door maps
//! to its wire answer and its one console row. It is still pure - no I/O, no await, no audit, no
//! grant, no second authorization pass. S5 P4 retired the `SUMMRISE_P4_ROUTER` and
//! `SUMMRISE_P5_ROUTE` flags: routing and the signed peer route are unconditional, and rollback is
//! the previous signed release.

mod grant;
mod resolve;
mod route;

/// How long one peer route may live: a one-shot routing fact, not a seven-day grant.
pub const PEER_ROUTE_TTL_MS: u64 = 30_000;

/// A route lifetime is a route's: non-zero and at most the wire maximum.
const _: () = assert!(
    PEER_ROUTE_TTL_MS > 0 && PEER_ROUTE_TTL_MS <= summrise_protocol::route::MAX_ROUTE_TTL_MS
);

pub use grant::{issue_route, issue_route_for, GrantInput, GrantRefusal, TargetGrantInput};
pub use grant::{issue_route_for_configured, issue_route_for_subkey, IssuedRoute};
pub use resolve::{resolve, ResolveDevice, ResolveRefusal, ResolveScope};
pub use route::{route, RouteDecision, RouteInput};

#[cfg(test)]
#[path = "grant/tests.rs"]
mod grant_tests;
#[cfg(test)]
#[path = "route/tests.rs"]
mod route_tests;

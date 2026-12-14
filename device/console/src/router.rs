//! The resolver: one versioned or legacy service spelling -> bounded online holders in one workspace.
//!
//! This is a library seam (P4's router role stays dormant), not a new HTTP door: `/mcp/all` keeps
//! its own resolution and is unchanged. The wire types live in `summrise_protocol::resolve` (P4-1);
//! this module is their first caller and adds no parallel schema.
//!
//! P4-2 adds [`route`] on top of [`resolve`]: the same holders and allow-list, plus the workspace
//! profile's one answer for the one device they leave, and a closed decision set the MCP door maps
//! to its wire answer and its one console row. It is still pure - no I/O, no await, no audit, no
//! grant, no second authorization pass - and [`ROUTER_FLAG`] (on by default; only an explicit
//! `0` turns it off) gates the door.

mod flags;
mod grant;
mod resolve;
mod route;

pub use flags::{enabled, route_grant_on, PEER_ROUTE_TTL_MS, ROUTER_FLAG, ROUTE_GRANT_FLAG};
#[cfg(test)]
use flags::{route_grant_enabled, router_enabled};
pub use grant::{issue_route, issue_route_for, GrantInput, GrantRefusal, TargetGrantInput};
pub(crate) use grant::{issue_route_for_configured, IssuedRoute};
pub use resolve::{resolve, ResolveDevice, ResolveRefusal, ResolveScope};
pub use route::{route, RouteDecision, RouteInput};

#[cfg(test)]
#[path = "router/flags/tests.rs"]
mod flags_tests;
#[cfg(test)]
#[path = "router/grant/tests.rs"]
mod grant_tests;
#[cfg(test)]
#[path = "router/route/tests.rs"]
mod route_tests;

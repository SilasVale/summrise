//! The console's HTTP surface, driven in-process: no socket is bound for the HTTP routes and every
//! temporary file lives under this test binary's own directory. The device channel is a real
//! WebSocket, so those tests bind an ephemeral loopback listener and drive it with a fake device.

mod common;

#[path = "console/activity_stream.rs"]
mod activity_stream;
#[path = "console/aggregate_tokens.rs"]
mod aggregate_tokens;
#[path = "console/audit_denials.rs"]
mod audit_denials;
#[path = "console/auth_session.rs"]
mod auth_session;
#[path = "console/channel_mcp.rs"]
mod channel_mcp;
#[path = "console/client_tokens.rs"]
mod client_tokens;
#[path = "console/compression.rs"]
mod compression;
#[path = "console/enrollment.rs"]
mod enrollment;
#[path = "console/fleet_day.rs"]
mod fleet_day;
#[path = "console/grants.rs"]
mod grants;
#[path = "console/join_route.rs"]
mod join_route;
#[path = "console/journal.rs"]
mod journal;
#[path = "console/live_catalogue.rs"]
mod live_catalogue;
#[path = "console/mesh_broker.rs"]
mod mesh_broker;
#[path = "console/presence.rs"]
mod presence;
#[path = "console/revocation.rs"]
mod revocation;
#[path = "console/router_resolve.rs"]
mod router_resolve;
#[path = "console/routes_doc.rs"]
mod routes_doc;
#[path = "console/run_audit.rs"]
mod run_audit;
#[path = "console/rust_shell.rs"]
mod rust_shell;
#[path = "console/services.rs"]
mod services;
#[path = "console/standard_mcp.rs"]
mod standard_mcp;
#[path = "console/terminal_stream.rs"]
mod terminal_stream;
#[path = "console/terminal_txns.rs"]
mod terminal_txns;
#[path = "console/web_access.rs"]
mod web_access;

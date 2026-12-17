//! The hub entry's three MCP doors: `/mcp` (principal proxy), `/mcp/:device` (device door) and
//! `/mcp/all` (fleet-token aggregate).
//!
//! Declared as `crate::entry::mcp` by `entry/mod.rs` (C6). Each door runs the same gates (hub role, wire shape,
//! credential, registry/policy, body bound, JSON-RPC envelope) and the same shared forward path
//! (trace, frame budget, one ingress row, self-or-dial, one unwrap and one audit pair).
//!
//! S4 owns everything in this directory. Control decisions come through [`control::McpControl`];
//! no handler names `summrise_control` directly.

#![allow(dead_code)] // C1–C2 land modules before the handlers that call every helper

pub(crate) mod aggregate;
pub(crate) mod audit;
pub(crate) mod control;
pub(crate) mod credentials;
pub(crate) mod forward;
pub(crate) mod group;
pub(crate) mod page_bridge;
pub(crate) mod present;
pub(crate) mod principal_gate;
pub(crate) mod production;
pub(crate) mod proxy;
pub(crate) mod resolve;
pub(crate) mod self_device;
pub(crate) mod standard;
pub(crate) mod state;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod wire;
pub(crate) mod wiring;

pub(crate) use state::McpState;
pub(crate) use wiring::{build_state, McpWiring};

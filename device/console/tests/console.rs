//! The console's HTTP surface, driven in-process: no socket is bound for the HTTP routes and every
//! temporary file lives under this test binary's own directory. S5 P4 retired the device channel
//! (the only WebSocket route), so every surviving row is driven through the router directly.

mod common;

#[path = "console/compression.rs"]
mod compression;
#[path = "console/health.rs"]
mod health;
#[path = "console/routes_doc.rs"]
mod routes_doc;
#[path = "console/run_audit.rs"]
mod run_audit;
#[path = "console/web_access.rs"]
mod web_access;

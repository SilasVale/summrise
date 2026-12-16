//! The console's HTTP surface, driven in-process: no socket is bound for the HTTP routes and every
//! temporary file lives under this test binary's own directory. The device channel is a real
//! WebSocket, so those tests bind an ephemeral loopback listener and drive it with a fake device.

mod common;

#[path = "console/auth_session.rs"]
mod auth_session;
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

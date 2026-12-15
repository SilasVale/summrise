//! The operator-side console: one service that authenticates the operator, keeps the console
//! session, forwards an operator's MCP exchange over the device's own outbound channel, and reads
//! the operation's records. It serves no page: the device entry is the page origin since C5c-3.
//!
//! The control plane (hosted workspace stores, enrollment, the device registry, grants, tokens,
//! workspace/member routes, mesh status and the principal-assertion mint) lives in
//! `summrise-control` since C5b M3b; this crate keeps only the console rows the later slices still
//! own (C5c sessions, S3 terminal, S4/S5 MCP, S4b/S5 audit/journal/denials, S5 ops/channel/live
//! tools, C5e installer) until C5d retires the console. Storage is the atomic JSON files
//! (`login.code`, `sessions.json`) plus the append-only records (`audit.db` for authenticated
//! actions and `denials.db` for failed authentication); a legacy `audit.jsonl`/`denials.jsonl` is
//! imported once on first open.
//!
//! The embedded page itself lives in `summrise-console-page` as a static role (the built page and
//! its brand assets) and is served by the device entry at `/`, `/app`, the icon paths and `/events`;
//! the console neither mounts nor links that crate any more.
//!
//! Everything testable is here in the library; `main.rs` is only the command line and the listener.

#![forbid(unsafe_code)]

mod access;
mod activity;
mod audit;
mod auth;
mod captures;
mod channels;
mod config;
pub mod cutover;
mod denials;
mod entry;
mod hash;
mod hex;
mod http;
mod jsonl;
mod mcp;
mod migration;
mod running;
mod setup;
mod store;

// Test-only, transitional: kept-route integration tests seed the moved stores through this seam
// instead of the removed HTTP routes. No production caller, no route, no route-document row; it
// retires with the console (C5d/C5e) and the kept routes' own handoff. See its module docs.
#[doc(hidden)]
pub mod testing;

// Domain state moved to the control crate; the console keeps these module names for its
// remaining live routes until C5d. No control handler, router or token module is re-exported:
// the list is domain-only (`summrise_control::{serve, preauth, token, identity}` are not named
// here or anywhere else in the console).
pub use summrise_control::{
    assertion, codes, devices, directory, grants, joins, revocations, router, tokens, workspace,
};

pub use access::{Access, AccessError, ACCESS_HEADER};
pub use config::{
    AccessConfig, Config, ConfigError, OpsPolicy, StartupError, SubkeyConfig, BIND_FLAG,
    DEFAULT_BIND, DEFAULT_PORT,
};
pub use devices::Device;
pub use grants::{
    canonical_message, Grant, GrantEnvelope, MAX_GRANT_LIFETIME_S, MIN_GRANT_LIFETIME_S,
};
pub use http::Console;
pub use migration::{rollback, snapshot, MigrationError};
pub use setup::{
    new_login_code, run as setup, write_login_code, Setup, GRANT_SEED_FILE, OPERATOR_TOKEN_FILE,
};
pub use store::LoginCode;

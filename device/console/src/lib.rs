//! The operator-side console: one service that authenticates the operator, keeps the device
//! registry, signs the grants a device verifies offline, and forwards an operator's MCP exchange
//! over the device's own outbound channel.
//!
//! The console is deliberately small. It is a broker, not a data path (design §5.2): it holds the
//! grant key, so a compromised console can mint grants, and the only thing that keeps that key
//! meaningful is that this service stays the operator's own. Storage is the atomic JSON files
//! (`devices.json`, `codes.json`, `tokens.json`, `connections.json` and the short-lived `login.code`)
//! plus two append-only SQLite records (`audit.db` for authenticated actions and `denials.db` for
//! failed authentication); a legacy `audit.jsonl`/`denials.jsonl` is imported once on first open.
//!
//! It also serves one embedded page at `/` (the React page in `device/console-page/web`, built by Vite
//! into `dist/index.html` and embedded at compile time): the operator's face on the same routes. The
//! page holds no secret and keeps the session it is given in memory.
//!
//! Everything testable is here in the library; `main.rs` is only the command line and the listener.

#![forbid(unsafe_code)]

mod access;
mod activity;
mod assertion;
mod audit;
mod auth;
mod captures;
mod channels;
mod config;
mod control_plane;
pub mod cutover;
mod denials;
mod directory;
mod entry;
mod grants;
mod hash;
mod hex;
mod http;
mod jsonl;
mod mcp;
mod migration;
mod revocations;
pub mod router;
mod running;
mod setup;
mod store;

// Domain state moved to the control crate; the console keeps these module names for its
// remaining live routes until C5d. No control handler, router or token module is re-exported.
pub use summrise_control::{codes, connections, devices, joins, tokens, workspace};

pub use access::{Access, AccessError, ACCESS_HEADER};
pub use config::{
    AccessConfig, Config, ConfigError, OpsPolicy, StartupError, SubkeyConfig, BIND_FLAG,
    DEFAULT_BIND, DEFAULT_PORT,
};
pub use control_plane::verify as verify_enrollment;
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

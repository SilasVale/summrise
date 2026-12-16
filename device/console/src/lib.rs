//! The operator-side console: a service that answers health and the staged
//! installer. It serves no page: the device entry is the page origin since C5c-3. It keeps no
//! browser session: a browser signs in at the hub entry, and the only operator identity the console
//! believes is the entry principal the entry dispatch verified in-process. The typed operator
//! token is the hub control role's custody, not the console's. The J reads (`/audit*`, `/journal*`,
//! `/denials`) retired here in T4b and are served by the hub entry (S4b). S5 P4 retired the device
//! channel, the console entry stream carrier and the data-plane cutover: the console opens no
//! channel and relays no entry frame.
//!
//! The control plane (hosted workspace stores, enrollment, the device registry, grants, tokens,
//! workspace/member routes, mesh status, the principal-assertion mint and the operator-token /
//! login-code / refresh exchange) lives in `summrise-control` since C5b M3b and C5c-1/2; this crate
//! keeps only the console rows the later slices still own (C5e installer, `/health`) until C5e
//! retires the console. Storage is the append-only records (`audit.db` for
//! authenticated actions and `denials.db` for failed authentication) plus the domain stores the
//! surviving rows read; a legacy `audit.jsonl`/`denials.jsonl` is imported once on first open.
//! The legacy console session store is never read or written at runtime: only the legacy reader in
//! `migration.rs` names it, for snapshot/rollback (C5d/C5e).
//!
//! The embedded page itself lives in `summrise-console-page` as a static role (the built page and
//! its brand assets) and is served by the device entry at `/`, `/app`, the icon paths and `/events`;
//! the console neither mounts nor links that crate any more.
//!
//! Everything testable is here in the library; `main.rs` is only the command line and the listener.

#![forbid(unsafe_code)]

mod activity;
mod audit;
mod config;
mod denials;
mod hash;
mod hex;
mod http;
mod jsonl;
mod migration;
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
pub use summrise_control::{assertion, devices, grants, revocations, tokens, workspace};

pub use config::{
    Config, ConfigError, StartupError, SubkeyConfig, BIND_FLAG, DEFAULT_BIND, DEFAULT_PORT,
};
pub use devices::Device;
pub use grants::{
    canonical_message, Grant, GrantEnvelope, MAX_GRANT_LIFETIME_S, MIN_GRANT_LIFETIME_S,
};
pub use http::Console;
pub use http::EntryPrincipal;
pub use migration::{rollback, snapshot, MigrationError};
pub use setup::{run as setup, Setup, GRANT_SEED_FILE, OPERATOR_TOKEN_FILE};

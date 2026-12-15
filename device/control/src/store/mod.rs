//! The hosted control stores under `<data>/control/`.
//!
//! Every file keeps the console's own name and full shape (plus the additive `hub` on
//! `workspace.json`), so a console-shaped fixture loads and a round-trip loses no field:
//! `workspace.json`, `tokens.json`, `devices.json`, `codes.json`, `join-codes.json`,
//! `connections.json`, `peer-revocations.json`, guarded by `control.lock`.
//!
//! The atomic-write helpers are re-exported here because the moved store modules call
//! `crate::store::write_json_atomic` etc. exactly as the console's did.

pub mod atomic;
pub mod codes;
pub mod connections;
pub mod devices;
pub mod joins;
pub mod lock;
pub mod revocations;
pub mod tokens;
pub mod workspace;

pub use atomic::*;

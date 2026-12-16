//! The hub role's control plane: the hosted workspace stores, the subkey-only minting
//! duties, the token/identity seams, and the in-process control router the hub entry mounts.
//!
//! This crate is the one home of the control role. It listens on no socket and runs no
//! binary: `summrise-device` opens a [`role::ControlRole`] under the hub role and mounts
//! [`serve::router`] behind the hub entry's assertion/CSRF/ingress path, plus
//! [`preauth::router`] outside that gate for `POST /devices`. `summrise-console` depends
//! on it temporarily only for the domain state types its remaining live routes still hold
//! and for [`ApiError`], which is re-exported at the crate root.
//!
//! Domain paths keep the console's module names (`workspace`, `tokens`, `devices`,
//! `codes`, `joins`, `connections`, `assertion`, `grants`, `control_plane`, `router`,
//! `directory`) through crate-root re-exports, so moved code and the console's temporary
//! re-export shims need no path rewrite.

#![forbid(unsafe_code)]

pub mod audit;
pub mod auth;
pub mod config;
pub mod directory;
pub mod hash;
pub mod hex;
pub mod identity;
pub mod mint;
pub mod offline;
pub mod preauth;
pub mod role;
pub mod router;
pub mod serve;
pub mod store;
pub mod token;

#[cfg(test)]
mod test_support;

pub use mint::{assertion, control_plane, grants};
pub use serve::error::ApiError;
pub use store::{codes, connections, devices, joins, revocations, tokens, workspace};

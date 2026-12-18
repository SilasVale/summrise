//! Slice 5 migration groundwork for the hostless group architecture (design §10, §11 slice 5).
//!
//! This module turns an existing 2.2.0 host-based group into the exact state-core input of the
//! hostless design and provides the operator tools around it:
//!
//! - [`hoststore`] reads a 2.2.0 host data directory (`control/group.json`,
//!   `control/workspace.json`, `control/devices.json`, `control/tokens.json`, `identity.key`,
//!   `audit.db`) without mutating it.
//! - [`bundle`] builds the host-signed migration bundle: group name, allowlisted members,
//!   post-migration admins, offline recovery anchor public key, policy, epoch mapping and the
//!   token mapping (`device`-kind tokens excluded, explicit non-empty device scopes, legacy
//!   epoch `None` mapped only at epoch 1, plugin tool names preserved, plaintext bearers never
//!   read or copied, pre-cutover token ids/hashes recorded for rollback accounting).
//! - [`genesis`] prepares, co-signs, verifies and imports the genesis fence into
//!   `<data>/group-hostless/v1/ledger.json` through the slice-1 [`crate::group::fence`] store.
//!   It uses the slice-1 fence types directly, so the imported ledger is the exact state-core
//!   input and slice 2 loads it as existing state.
//! - [`anchor`] is the offline anchor tooling: key generation (the seed is written only to the
//!   operator's offline medium and never to a runtime data directory), seed inspection and
//!   anchor-signed recovery/rotation fences.
//! - [`legacy`] is the legacy-authority boundary: it classifies and refuses old 2.2.0 host
//!   grants, routes, control facts, epoch-subkey signatures and old group RPC frames, and it
//!   detects/retires the old host-mode authority files before hostless state is written.
//! - [`rollback`] builds the executable rollback plan (option (b): named pre-cutover token
//!   revocations, hostless-minted tokens lost, re-enrolment; option (a) E+1 custody constraints
//!   are reported, not assumed).
//! - [`cli`] exposes `summrise-device hostless-genesis <subcommand>`.
//!
//! The old 2.2.0 host authority files are never modified by export or import except by the
//! explicit [`legacy::retire_legacy_authority`] move into an operator-chosen offline backup
//! directory. The running canary, the `v2.2.0` tag/mirror and the old runtime paths are
//! untouched: nothing here is wired into the 2.2.0 boot or group client.

pub mod anchor;
pub mod bundle;
pub mod cli;
pub mod error;
pub mod genesis;
pub mod hoststore;
pub mod legacy;
pub mod rollback;
mod util;

#[cfg(test)]
mod tests;

pub use error::{MigrationError, Result};

//! The device's pinned peer-revocation snapshot.
//!
//! The console signs a *full* snapshot of revoked peer ids with the one grant key this device
//! already pins (the `PeerRevocationsV1` snapshot). This module is the device's half: it verifies the
//! signature and the pinned workspace, keeps the snapshot monotonic by its own
//! `revocation_epoch`, and persists it atomically so a revoked peer stays refused after an
//! offline restart.
//!
//! **The file is the pin.** It is re-verified on every load: a corrupt or unverifiable file is a
//! typed refusal, never an empty set - an empty set would silently un-revoke everyone. The
//! `issued_at_ms` is carried but never trusted for freshness; only a strictly higher epoch
//! replaces a stored snapshot.
//!
//! **A control frame is not a call.** Applying a snapshot writes no audit row and no journal row;
//! the refusals it causes are audited by the one admission pass that reads it, not here.

#[cfg(test)]
use summrise_protocol::revocations::{PeerRevocationsV1, RevocationsError};

mod applied;
mod error;
mod flags;
mod pin;
mod store;

pub(crate) use applied::Applied;
pub(crate) use error::StoreError;
use flags::STORE_VERSION;
pub(crate) use flags::{enabled, REVOCATIONS_FILE};
pub(crate) use pin::{shared, RevocationPin};

#[cfg(test)]
mod tests;

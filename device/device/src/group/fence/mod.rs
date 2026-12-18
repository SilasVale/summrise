//! Hostless group state core (slice 1) — pure, transport-free safety rules.
//!
//! This module implements the approved 2026-12-18 hostless design §6.2/§6.3/§8 state
//! core: canonical fence checkpoints, signed operations referencing the current fence,
//! deterministic reduction/re-fold, admin quorum and conflict rules, anchor recovery,
//! invites and admission, token/epoch coupling, caps and compaction. It is deliberately
//! not wired into the running 2.2.0 runtime yet (slice 2/3); nothing here changes the
//! shipped host-based group or its canary.
//!
//! The state is a pure function of the genesis fence and a set of signed records:
//! [`Ledger::resolve`] selects the canonical fence chain; [`Ledger::live`] additionally
//! folds the valid operations after the canonical head. Applying a conflicting fence or
//! an anchor recovery fence is always a re-computation from the records, so a previously
//! applied admin fence is retracted together with its derived operations (§6.2).
//!
//! All keys are Ed25519 verifying keys (64 lowercase hex characters): a device id is the
//! device's own public key, and the offline recovery anchor is a separate key pair whose
//! public key lives in the fence snapshot. The runtime never holds the anchor seed.

#![allow(dead_code)] // staged slice 1: wired into the hostless runtime in slices 2/3.

mod chain;
mod codec;
mod model;
mod reduce;
mod store;

#[cfg(test)]
mod tests;

/// A stable, named refusal. `code` is for tests and later wire/log projection; `detail`
/// explains the refusal for tests and diagnostics and is never a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FenceError {
    pub code: &'static str,
    pub detail: String,
}

impl FenceError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for FenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for FenceError {}

/// Result alias used throughout the state core.
pub type Result<T> = std::result::Result<T, FenceError>;

pub(crate) fn err<T>(code: &'static str, detail: impl Into<String>) -> Result<T> {
    Err(FenceError::new(code, detail))
}

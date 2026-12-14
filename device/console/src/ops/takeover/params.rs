//! The takeover request shape: bounded fields and the body parser.
//!
//! A pure move from `ops/takeover.rs`: [`TakeoverParams`] is the only JSON
//! object a takeover request may be, and [`parse_body`] parses it, under the
//! same bounds the handler always enforced. The parent re-exports both so
//! `ops::takeover::parse_body` keeps its path.

use serde::Deserialize;

/// A bounded device id, a bounded lease and an **explicit** confirmation. Nothing defaults to
/// "confirmed": a client cannot take ownership by omitting the field.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct TakeoverParams {
    pub(crate) target: Option<String>,
    pub(crate) lease_ms: Option<u64>,
    pub(crate) confirm: Option<bool>,
}

/// Only a JSON object of these fields is a takeover request. Reuse the same shape in the handler
/// and in tests so a malformed body can never be mistaken for a confirmation.
pub(crate) fn parse_body(bytes: &[u8]) -> Option<TakeoverParams> {
    serde_json::from_slice::<TakeoverParams>(bytes).ok()
}

pub(super) const MAX_TARGET_LEN: usize = 128;
pub(super) const MAX_LEASE_MS: u64 = 600_000;

//! The `http` module's shared constants and clock type: the values every route submodule
//! names through `super::`.
//!
//! `http.rs` stays the module assembly (router, state, wiring); this file holds the console's clock
//! type and the fixed values its route submodules share. Nothing here decides a request.

use std::sync::Arc;

/// The clock the console reads, in Unix milliseconds.
///
/// It is a value rather than a direct `SystemTime::now` call so a test can advance it: an expiry that
/// takes a day to observe is an expiry nobody tests.
pub(super) type Now = Arc<dyn Fn() -> u64 + Send + Sync>;

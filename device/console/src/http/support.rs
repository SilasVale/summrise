//! The `http` module's shared constants and small helpers: the values and total functions every
//! route submodule names through `super::`.
//!
//! `http.rs` stays the module assembly (router, state, wiring); this file holds the fixed numbers a
//! request is bounded by, the console's clock type, and the three helpers that lock, read the clock
//! and canonicalise a device id. Nothing here decides a request.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::hex;

/// How far a device's clock may be from the console's when it registers: five minutes.
pub(super) const REGISTRATION_SKEW_MS: u64 = 5 * 60 * 1000;

/// The header a trusted reverse proxy uses to name the operator it let in.
///
/// Not a credential on its own: the console believes it only when the connection arrives from the
/// address `--trusted-proxy` names, and the proxy overwrites whatever the browser sent. A request
/// from anywhere else is asked for the operator token even when it carries this header.
pub(super) const PROXY_IDENTITY_HEADER: &str = "x-forwarded-user";

/// The env var naming the console's allowed cross-origin origins (CSRF-1): a
/// comma-separated list of whole `scheme://authority` origins. Unset (or an
/// all-empty value) derives the expected origin from the request Host instead.
pub(super) const ALLOWED_ORIGINS_ENV: &str = "SUMMRISE_CONSOLE_ALLOWED_ORIGINS";

/// The env var selecting the session cookie's `Secure` mode (CSRF-1 §8):
/// `1` always secure, `0` never (the plaintext-deployment escape hatch),
/// unset automatic (secure except plain-HTTP loopback development).
pub(super) const SECURE_COOKIE_ENV: &str = "SUMMRISE_CONSOLE_SECURE_COOKIE";

/// How long the console tells an operator's client to wait before retrying a reconnecting device.
pub(super) const RETRY_AFTER_MS: u64 = 1_000;

/// How many sessions the store keeps.
///
/// One operator, a handful of browsers. Signing in mints a session for an Access-verified request
/// that carried no cookie, so without a cap a browser that refuses cookies would append one per page
/// load and every request would scan the growing list. The oldest is dropped, which is the one a
/// person is least likely to be using.
pub(super) const MAX_SESSIONS: usize = 32;

/// The largest body the standard MCP endpoint buffers, after the grant has been verified.
///
/// It matches the device's own `/mcp` cap: a body a client can send to one end must not be refused
/// by the other for a reason that is not the tool's.
pub(super) const MAX_STANDARD_MCP_BODY_BYTES: usize = 8 * 1024 * 1024;

/// How long the console tells an operator's client to wait before retrying a busy device.
pub(super) const BUSY_RETRY_AFTER_MS: u64 = 250;

/// The clock the console reads, in Unix milliseconds.
///
/// It is a value rather than a direct `SystemTime::now` call so a test can advance it: an expiry that
/// takes a day to observe is an expiry nobody tests.
pub(super) type Now = Arc<dyn Fn() -> u64 + Send + Sync>;

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
pub(super) fn audit_device_id(presented: &str) -> Option<String> {
    hex::decode_32(presented).map(|bytes| hex::encode(&bytes))
}

/// Lock a mutex, ignoring poisoning: a panic in one handler must not stop the process from serving
/// the rest, and every value guarded here is replaced rather than repaired.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The wall clock, in Unix milliseconds: the default the console's [`Now`] reads at load.
pub(super) fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

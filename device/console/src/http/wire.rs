//! The console's shared wire helpers: an id the audit may name, the bearer reader the device
//! channel uses and the one mutex/clock pair.
//!
//! Split from the parent `http.rs`; the parent re-exports these items, so every surviving path
//! is unchanged. The principal-assertion mint and the enrollment/registration DTOs that used to
//! live here moved with their handlers to `summrise-control` (C3b of C5b M3b). C5c-5 removed the
//! sign-in exchange (`/auth`) and its answer shapes with the console session.

use super::*;

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
pub(crate) fn audit_device_id(presented: &str) -> Option<String> {
    hex::decode_32(presented).map(|bytes| hex::encode(&bytes))
}

/// The bearer token from the request headers, decoded to its 32 bytes.
///
/// The device channel is the one surviving caller: it presents the token registration returned.
/// No console route turns a bearer into an operator any more — the console keeps no session and
/// believes only the entry principal.
pub(crate) fn bearer_secret(headers: &HeaderMap) -> Option<[u8; 32]> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    hex::decode_32(value.strip_prefix("Bearer ")?)
}

/// Lock a mutex, ignoring poisoning: a panic in one handler must not stop the process from serving
/// the rest, and every value guarded here is replaced rather than repaired.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

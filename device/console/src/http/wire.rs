//! The console's shared wire helpers: an id the audit may name, the sign-in answer shape and
//! the one mutex/clock pair.
//!
//! Split from the parent `http.rs`; the parent re-exports these items, so every surviving path
//! is unchanged. The principal-assertion mint and the enrollment/registration DTOs that used to
//! live here moved with their handlers to `summrise-control` (C3b of C5b M3b).

use super::*;

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
pub(crate) fn audit_device_id(presented: &str) -> Option<String> {
    hex::decode_32(presented).map(|bytes| hex::encode(&bytes))
}

/// `POST /auth`: the operator's credential, typed into the sign-in form or carried by a
/// `--login-link` URL. Exactly one of the two members is used.
#[derive(Deserialize)]
pub(crate) struct AuthRequest {
    /// The operator token, typed into the sign-in form.
    #[serde(default)]
    pub(crate) token: Option<String>,
    /// A one-time code from `--login-link`, which the link puts in the URL.
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct AuthResponse {
    pub(crate) token: String,
    pub(crate) expires_at_ms: u64,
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

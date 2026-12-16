//! The console's shared wire helpers: the one mutex/clock pair.
//!
//! Split from the parent `http.rs`; the parent re-exports these items, so every surviving path
//! is unchanged. The principal-assertion mint and the enrollment/registration DTOs that used to
//! live here moved with their handlers to `summrise-control` (C3b of C5b M3b). C5c-5 removed the
//! sign-in exchange (`/auth`) and its answer shapes with the console session; S5 P4 removed the
//! device channel's audit-id and bearer readers with the channel stack.

use super::*;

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

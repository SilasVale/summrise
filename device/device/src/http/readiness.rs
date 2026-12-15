//! Readiness verdict for `/api/health` and `/api/status`.
//!
//! Both probes answer from the same decision: the state document must read, and a credential-pin
//! write failure raises the in-memory floor but leaves the next boot unable to restore it. The
//! handlers stay in [`crate::http`]; this module owns only the verdict they share.

use super::*;

/// Readiness, not liveness: the answer follows the state document on every probe.
///
/// A process whose `state.json` cannot be read is still alive, but it cannot record a session row,
/// reconcile a swap, or repair anything: to the launcher's probes and the app's own watchdog it must
/// not look healthy. Re-reading is the cheaper correct choice here — one small file per probe, and
/// the answer recovers the moment an operator replaces the document, without a restart or a flag
/// that a successful read would have to remember to clear.
///
/// A pin that could not be persisted degrades the same way with the closed `pin:` code: the
/// in-memory floor is raised, but a restart would not restore it, so the launcher and tray must
/// see the process as not ready rather than trust the next boot to keep the floor.
pub(super) fn readiness(
    state_error: Option<&str>,
    pin_degraded: Option<&str>,
) -> (StatusCode, Option<DegradedHealth>) {
    if let Some(error) = state_error {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Some(DegradedHealth {
                status: "degraded",
                reason: format!("state: {error}"),
            }),
        );
    }
    if let Some(code) = pin_degraded {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Some(DegradedHealth {
                status: "degraded",
                reason: format!("pin: {code}"),
            }),
        );
    }
    (StatusCode::OK, None)
}

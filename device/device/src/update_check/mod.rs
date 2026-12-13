//! When this device looks for a release, and why.
//!
//! A schedule alone assumes the machine is awake when the timer fires. It is not: the two devices
//! measured on 2026-11-05 sleep when idle, so a scheduled check that fires during sleep never runs
//! and the device can sit on an old release indefinitely. The console channel is the wake signal —
//! it drops when the machine sleeps and reconnects when it wakes — and the service start is the
//! other. Both ask the same function the schedule asks; none of them can bypass the guard.
//!
//! **One function, one guard.** [`UpdateChecker::trigger`] is the only way a check starts. It takes
//! at most one attempt in flight, at most one attempt in any ten minutes, and after a failed probe
//! it refuses every trigger for thirty minutes. The spacing is persisted in `state.json`
//! (`update.lastCheck`), so a crash-looping service does not turn a restart into a check loop.
//!
//! **A check does not fight an install.** A non-idle update phase ([`UpdatePhase`]) means a stage,
//! a swap or a pointer move is in progress; the trigger returns without touching the network.
//!
//! **The decision stays in one place.** This module owns *when*; [`crate::updater`] owns *whether*.
//! The probe is the same `check_update_with` the operator's `--check-update` calls, with the same
//! key, install root and rollback memory, and the same handoff to the launcher.

mod checker;
pub use checker::*;

mod probe;

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub(crate) use test_support::test_checker;
#[cfg(test)]
mod tests;

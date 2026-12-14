//! The device's serve start path.
//!
//! [`startup`] owns the boot sequence that turns a parsed configuration into a serving
//! process: the state document and files root are established before anything is served.
//! [`stage`] owns the hidden update modes (`--stage` and `--check-update`) that hand a
//! verified release to the launcher.

mod stage;
mod startup;

pub(crate) use stage::{
    check_update_exit_code, check_update_from_args, clear_update_source_from_args,
    report_check_update, report_swap, set_update_source_from_args, stage_from_args,
    CheckUpdateModeError, StageModeError, BASELINE_SIDECAR,
};
#[cfg(test)]
pub(crate) use startup::ensure_state;
pub(crate) use startup::run;

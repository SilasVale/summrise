//! The installer's `SummriseRepair` scheduled task: keep the task's action pointed at this
//! install's native `summrise-ops.exe repair …` command.
//!
//! Extracted from `win.rs`. The items keep the reach they had in the parent through
//! `pub(super)`; the supervisor and the install modes call `ensure_repair_task`. The Task
//! Scheduler work itself is `summrise_ops::repair`, shared with the installer and the app.

use super::*;

/// Ensure the installer's five-minute `SummriseRepair` task runs the native repair action.
///
/// The measured failure this closes: the 9VH carried `Command=C:\Program` +
/// `Arguments=Files\Summrise\repair.cmd` from the 0.3.279 installer, ran `0x80070002` every five
/// minutes, and no channel update touched it because the installer is what writes the task. The
/// action is re-registered only when it is not the native repair command; a task that is merely
/// disabled is left alone, because disabling it is the documented way to keep a machine down on
/// purpose.
pub(super) fn ensure_repair_task(config: &Config) {
    use summrise_launch::RepairTaskOutcome;
    match summrise_launch::ensure_repair_task(&config.install, &config.data, config.port) {
        RepairTaskOutcome::ReRegistered => eprintln!(
            "launch: re-registered the SummriseRepair task: its action was not the native repair command"
        ),
        RepairTaskOutcome::Registered => {
            eprintln!("launch: registered the missing SummriseRepair task")
        }
        RepairTaskOutcome::Failed(reason) => eprintln!(
            "launch: warning: could not ensure the SummriseRepair task: {reason}"
        ),
        RepairTaskOutcome::Current => {}
    }
}

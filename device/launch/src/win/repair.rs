//! The installer's `SummriseRepair` scheduled task: run `schtasks` invisibly and keep the
//! task's action pointed at this install's `repair.cmd`.
//!
//! Extracted from `win.rs`. The items keep the reach they had in the parent through
//! `pub(super)`; the supervisor and the install modes call `ensure_repair_task`.

use super::*;

/// Run `schtasks` without giving it a console window and capture its answer.
///
/// The launcher is a service, so a console child would not be seen there; `summrise-launch run` is
/// also how a human exercises it, and a black window flashing for every boot is not acceptable.
pub(super) fn run_schtasks(args: &[String]) -> io::Result<summrise_launch::RepairTaskToolRun> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    Ok(summrise_launch::RepairTaskToolRun {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
}

/// Ensure the installer's five-minute `SummriseRepair` task starts this install's `repair.cmd`.
///
/// The measured failure this closes: the 9VH carried `Command=C:\Program` +
/// `Arguments=Files\Summrise\repair.cmd` from the 0.3.279 installer, ran `0x80070002` every five
/// minutes, and no channel update touched it because the installer is what writes the task. The
/// action is re-registered only when it is not the quoted script; a task that is merely disabled is
/// left alone, because disabling it is the documented way to keep a machine down on purpose.
pub(super) fn ensure_repair_task(config: &Config) {
    use summrise_launch::RepairTaskOutcome;
    match summrise_launch::ensure_repair_task(&config.install, run_schtasks) {
        RepairTaskOutcome::Registered { stale: true } => eprintln!(
            "launch: re-registered the SummriseRepair task: its action was not the quoted repair.cmd"
        ),
        RepairTaskOutcome::Registered { stale: false } => {
            eprintln!("launch: registered the missing SummriseRepair task")
        }
        RepairTaskOutcome::Failed(reason) => eprintln!(
            "launch: warning: could not ensure the SummriseRepair task: {reason}"
        ),
        RepairTaskOutcome::Current | RepairTaskOutcome::NoScript => {}
    }
}

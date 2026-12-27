//! The `SummriseRepair` task, as the launcher ensures it.
//!
//! The Task Scheduler access, the expected action and the health read live in `summrise-ops`
//! (`summrise_ops::repair`), shared with the installer's `repair register` and the app's start
//! hook. That is the one implementation: the launcher, the app and the installer cannot write
//! three different registrations. This module only supplies the install's configuration and
//! re-exports the outcome the Windows supervisor logs.
//!
//! **A CHANNEL UPDATE CANNOT REPLACE THE LAUNCHER.** The launcher is the stable root of the repair
//! path; only an installer writes it. A wrong registration written by an old installer therefore
//! has to be repaired by whichever process the update did replace — the app — and by a launcher
//! that was installed after the fix. Both call this module, and both now call the same native
//! Task Scheduler implementation.

use std::path::Path;

use summrise_ops::repair::{self, RepairConfig};

/// What the launcher did about the task.
pub use summrise_ops::repair::EnsureOutcome as Outcome;

/// The native repair configuration for the launcher's install, data root and port.
pub fn config(install: &Path, data: &Path, port: u16) -> RepairConfig {
    RepairConfig::new(install, data, port)
        .with_seed_sidecar(install.join("summrise-device.sidecar.json"))
}

/// Ensure the install's repair task runs the native `summrise-ops.exe repair …` action.
///
/// A task whose action is already right is left exactly as it is — including a deliberately
/// disabled one, which is how the installer's own comment says a machine is kept down.
pub fn ensure(install: &Path, data: &Path, port: u16) -> Outcome {
    repair::ensure_task(&config(install, data, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_name_is_the_one_the_installer_registers() {
        assert_eq!(summrise_ops::repair::TASK_NAME, "SummriseRepair");
    }

    #[test]
    fn the_config_seeds_the_service_from_the_install_sidecar() {
        let config = config(
            Path::new(r"C:\Program Files\Summrise"),
            Path::new(r"C:\Program Files\Summrise\data"),
            18080,
        );
        assert_eq!(
            config.seed_sidecar,
            Path::new(r"C:\Program Files\Summrise").join("summrise-device.sidecar.json")
        );
        assert_eq!(config.port, 18080);
    }
}

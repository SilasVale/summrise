//! The hand-off: how a staged release reaches the launcher.
//!
//! The launcher is the only process that installs. This module builds its call (the mode, the
//! version directory or the staged file, and the options), runs it, and reads its answer, so a
//! refused install is a typed error and a successful one is a [`Handoff`].

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::release::{launcher_exe, StageError, Staged, StagedRelease, APP_EXE};
use super::swap::request_swap;

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The handoff: the launcher installs a version, or the supervisor polls a request
// ─────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherMode {
    /// `--install-version <dir> <sidecar>`: move the pointer; the owner restarts the child.
    InstallVersion,
    /// `--apply <staged-exe> <sidecar>`: move the pointer and restart the service now.
    Apply,
}

impl LauncherMode {
    /// The mode's command-line flag.
    pub fn flag(self) -> &'static str {
        match self {
            LauncherMode::InstallVersion => "--install-version",
            LauncherMode::Apply => "--apply",
        }
    }
}

/// The options a handoff needs that are not in the release.
///
/// The two layouts need different answers, and only the caller knows whether the service must be
/// restarted as part of this call:
///
/// - a supervised app is restarted by its supervisor once it exits, so [`HandoffOptions::pointer`]
///   (`--install-version`) is enough and does not stop the running service;
/// - an operator-facing one-shot (`--stage`, `--check-update`) must leave the new version running,
///   so [`HandoffOptions::restart`] (`--apply`) stops and restarts the owner.
/// - a rollback restores a version directory that Setup installed, whose first-generation sidecar
///   is signed by the launcher key: [`HandoffOptions::rollback`]
///   (`--install-version ... --restart`) both restarts the owner and accepts either signing key.
///
/// A legacy install ignores both: it keeps the supervisor's `swap.request.json` handoff exactly as
/// it was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HandoffOptions {
    /// Restart the service now (`--apply`) instead of only moving the pointer.
    pub restart: bool,
    /// Restart through `--install-version ... --restart` instead of `--apply`.
    ///
    /// `--apply` verifies the staged sidecar with the release key only; a Setup-installed version
    /// directory can carry a launcher-key sidecar, which only `--install-version` accepts.
    pub install_version: bool,
    /// The data directory the launcher's candidate probe copies; `None` uses its default.
    pub data: Option<PathBuf>,
    /// The port the restarted service is health-checked on; `None` uses the launcher's default.
    pub port: Option<u16>,
}

impl HandoffOptions {
    /// Pointer-only: the one a supervised app uses before it exits for its restart.
    pub fn pointer() -> Self {
        Self::default()
    }

    /// The service-restarting handoff (`--apply`).
    pub fn restart() -> Self {
        Self {
            restart: true,
            ..Self::default()
        }
    }

    /// The rollback handoff (`--install-version ... --restart`).
    ///
    /// A Setup-installed previous version carries a first-generation sidecar signed by the
    /// launcher key; `--apply` refuses it, while `--install-version` accepts both keys and
    /// `--restart` still stops/starts the owner and requires the restored version to answer.
    pub fn rollback() -> Self {
        Self {
            restart: true,
            install_version: true,
            ..Self::default()
        }
    }

    /// The data directory the launcher's probe must copy.
    pub fn with_data(mut self, data: Option<PathBuf>) -> Self {
        self.data = data;
        self
    }

    /// The port the restarted service serves on.
    pub fn with_port(mut self, port: Option<u16>) -> Self {
        self.port = port;
        self
    }
}

/// One launcher invocation, as the stager decided it.
///
/// This is a value, not a side effect, so a test can assert exactly which mode and paths the stager
/// chose without starting a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherCall {
    /// `<install>/summrise-launch.exe`.
    pub launcher: PathBuf,
    /// The mode that installs the version.
    pub mode: LauncherMode,
    /// Append `--restart` (only meaningful with `--install-version`).
    pub restart: bool,
    /// The install root the launcher is told with `--install`.
    pub install: PathBuf,
    /// `<install>/versions/<name>`.
    pub version_dir: PathBuf,
    /// `<install>/versions/<name>/summrise-device.json`.
    pub sidecar: PathBuf,
    /// The data directory (`--data`), when the caller knows it.
    pub data: Option<PathBuf>,
    /// The service port (`--port`), when the caller knows it.
    pub port: Option<u16>,
}

impl LauncherCall {
    /// The staged executable the launcher reads.
    ///
    /// Both install modes read the one file the stager wrote, `<install>/versions/<name>/
    /// summrise-device.exe`; the modes only spell it differently. `--install-version` is handed the
    /// version directory and joins [`APP_EXE`] itself; `--apply` is handed the file. Passing the
    /// directory to `--apply` is the measured 0.3.286 refusal: the loader hashed the directory as
    /// the artifact and reported "staged artifact … is missing".
    pub fn staged(&self) -> PathBuf {
        self.version_dir.join(APP_EXE)
    }

    /// The argv after the launcher's own path.
    pub fn arguments(&self) -> Vec<OsString> {
        // The first argument is the target, and the two modes name it differently:
        // `--install-version <version-dir> <sidecar>`, `--apply <staged-exe> <sidecar>`.
        let target = match self.mode {
            LauncherMode::InstallVersion => self.version_dir.clone(),
            LauncherMode::Apply => self.staged(),
        };
        let mut arguments = vec![
            OsString::from(self.mode.flag()),
            target.as_os_str().to_owned(),
            self.sidecar.as_os_str().to_owned(),
            OsString::from("--install"),
            self.install.as_os_str().to_owned(),
        ];
        if let Some(data) = &self.data {
            arguments.push(OsString::from("--data"));
            arguments.push(data.as_os_str().to_owned());
        }
        if let Some(port) = self.port {
            arguments.push(OsString::from("--port"));
            arguments.push(OsString::from(port.to_string()));
        }
        if self.mode == LauncherMode::InstallVersion && self.restart {
            arguments.push(OsString::from("--restart"));
        }
        arguments
    }
}

/// Runs one launcher invocation. The seam that lets the stager be tested without a process.
pub trait Launcher {
    /// Install the version named by `call`; `Ok(())` means the launcher exited successfully.
    fn perform(&self, call: &LauncherCall) -> Result<(), StageError>;
}

/// The real launcher: the stable binary beside the app.
pub struct LauncherProcess;

impl Launcher for LauncherProcess {
    fn perform(&self, call: &LauncherCall) -> Result<(), StageError> {
        // The launcher's stderr is captured through a file, not a pipe. `--apply` may leave a
        // console-mode child running with the inherited handle, and a pipe would keep
        // `Command::output` waiting for an EOF that arrives when that child finally exits.
        let (stderr_path, stderr_file) = crate::fsutil::create_new_sibling(
            &call.install.join("launcher.stderr"),
        )
        .map_err(|error| {
            StageError::Io(io::Error::new(
                error.kind(),
                format!(
                    "cannot create a file for the launcher's answer in {}: {error}",
                    call.install.display()
                ),
            ))
        })?;

        let status = Command::new(&call.launcher)
            .args(call.arguments())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file))
            .status();
        let reason = fs::read(&stderr_path)
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
            .unwrap_or_default();
        let _ = fs::remove_file(&stderr_path);
        let status = status.map_err(|error| {
            StageError::Io(io::Error::new(
                error.kind(),
                format!(
                    "cannot run the launcher {}: {error}",
                    call.launcher.display()
                ),
            ))
        })?;
        if status.success() {
            return Ok(());
        }
        Err(StageError::Launcher {
            code: status.code(),
            reason: if reason.is_empty() {
                format!("the launcher exited with {status}")
            } else {
                reason
            },
        })
    }
}

/// What a successful handoff did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// A legacy install: the request the supervisor polls was written at this time.
    Swap {
        /// The request's timestamp, which [`await_swap_result`] needs.
        requested_at_ms: u64,
    },
    /// A versioned install: the launcher installed the version in this mode.
    Installed {
        /// The mode the launcher ran.
        mode: LauncherMode,
    },
}

/// Hand a staged release to whatever installs it on this layout.
///
/// A legacy install writes `swap.request.json` exactly as before. A versioned install runs the
/// launcher's `--install-version` (or `--apply`), and the launcher's refusal is returned with its
/// own reason. No failure path here removes the staged version or touches `current.txt`: the
/// launcher owns the pointer, and a version directory that failed its probe stays on disk for the
/// next attempt or an operator's inspection.
pub fn hand_off(
    install: &Path,
    release: &StagedRelease,
    options: &HandoffOptions,
) -> Result<Handoff, StageError> {
    hand_off_with(install, release, options, &LauncherProcess)
}

/// [`hand_off`] with the launcher supplied, so a test can assert the call without a process.
pub fn hand_off_with(
    install: &Path,
    release: &StagedRelease,
    options: &HandoffOptions,
    launcher: &dyn Launcher,
) -> Result<Handoff, StageError> {
    let (version_dir, sidecar) = match &release.staged {
        Staged::Pair { .. } => {
            return Ok(Handoff::Swap {
                requested_at_ms: request_swap(install, release)?,
            });
        }
        Staged::Version { dir, sidecar } => (dir.clone(), sidecar.clone()),
    };

    let mode = if options.restart && !options.install_version {
        LauncherMode::Apply
    } else {
        LauncherMode::InstallVersion
    };
    let call = LauncherCall {
        launcher: launcher_exe(install),
        mode,
        restart: options.restart && mode == LauncherMode::InstallVersion,
        install: install.to_path_buf(),
        version_dir,
        sidecar,
        data: options.data.clone(),
        port: options.port,
    };
    // The stage writes the artifact the launcher reads; if it is not there now, the honest answer
    // is the path that is missing, not a launcher run that can only refuse it. The launcher's own
    // loader re-checks the file, so this is the earlier, named half of the same refusal.
    let staged_exe = call.staged();
    match fs::metadata(&staged_exe) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(StageError::MissingArtifact(staged_exe)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(StageError::MissingArtifact(staged_exe));
        }
        Err(error) => {
            return Err(StageError::Io(io::Error::new(
                error.kind(),
                format!(
                    "cannot inspect the staged artifact {}: {error}",
                    staged_exe.display()
                ),
            )));
        }
    }
    launcher.perform(&call)?;
    Ok(Handoff::Installed { mode })
}

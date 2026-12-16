//! Every filesystem name the launcher touches, spelled once.
//!
//! The launcher is the only writer of the app binary, so its paths are part of its contract: the
//! installer, the app's update stager, and the Windows lifecycle test all have to agree with what is
//! below. A hand-joined `install.join("summrise-device.exe")` elsewhere is a second spelling of the
//! same fact, and the two eventually disagree.
//!
//! The baseline is three generations, never one pair of loose files (fix design F2):
//!
//! ```text
//! <install>/baseline/current/summrise-device.exe + baseline.json   the pair that boots
//! <install>/baseline/previous/summrise-device.exe + baseline.json   the pair to fall back to
//! <install>/baseline/pending/summrise-device.exe + baseline.json    staged, not yet proven
//! ```
//!
//! A versioned install (2026-11-05 design) replaces the single app binary with one directory per
//! release, named by a pointer:
//!
//! ```text
//! <install>/current.txt                       the one mutable fact: "0.3.274"
//! <install>/previous.txt                      what current.txt named before the last switch
//! <install>/versions/0.3.274/summrise-device.exe + summrise-device.json
//! ```
//!
//! A missing `current.txt` is the pre-versioned layout: `<install>/summrise-device.exe` repaired
//! from `baseline/current`, exactly as before. The installer owns the one-time migration.

use std::path::{Path, PathBuf};

/// The app binary, relative to the install root (design §4.1).
pub const APP_EXE: &str = "summrise-device.exe";

/// The launcher's own binary name, used to refuse to kill a recycled PID that is not us.
pub const LAUNCHER_EXE: &str = "summrise-launch.exe";

/// The baseline directory under the install root. Its generations are written by the launcher only,
/// after a verified install or update (design §4.4).
pub const BASELINE_DIR: &str = "baseline";

/// The sidecar file name inside every generation directory.
pub const BASELINE_SIDECAR: &str = "baseline.json";

/// The sidecar name of the pre-generation layout: `<install>/baseline/summrise-device.json`.
///
/// A tree installed before the generation transaction has one flat pair beside the `current`
/// directory instead of a generation of its own. `--install-service` migrates it (NEW-1).
pub const FLAT_SIDECAR: &str = "summrise-device.json";

/// The generation directory names.
pub const CURRENT_DIR: &str = "current";
/// The generation directory a successful update came from, kept for one rollback.
pub const PREVIOUS_DIR: &str = "previous";
/// The generation written by an adoption and not yet proven by a health probe.
pub const PENDING_DIR: &str = "pending";
/// Where a replacement is built and verified before it is rotated into `current`.
///
/// A name of its own, not `pending`: `pending` is an update's staging area and the supervisor
/// discards it at start, while this one exists only inside an install running as root and is renamed
/// into `current` by the same call that created it.
pub const STAGING_DIR: &str = "replacing";

/// `<install>/summrise-device.exe` — the one binary the app may never write.
pub fn app_exe(install: &Path) -> PathBuf {
    install.join(APP_EXE)
}

/// `<install>/versions` — one directory per release, none of them mutable once named.
pub const VERSIONS_DIR: &str = "versions";

/// `<install>/current.txt` — one line naming the version directory to run.
///
/// This is the one mutable fact of an install. It is written by `--install-version`/`--apply` and
/// read by the supervisor at every start; a missing file means a pre-versioned (flat) install.
pub const CURRENT_POINTER: &str = "current.txt";

/// `<install>/previous.txt` — the version directory `current.txt` named before the last switch.
///
/// It exists only to make the rollback a pointer write. It is consumed by that rollback.
pub const PREVIOUS_POINTER: &str = "previous.txt";

/// The signed sidecar inside every version directory, beside the app binary.
pub const VERSION_SIDECAR: &str = "summrise-device.json";

/// `<install>/versions` — the parent of every version directory.
pub fn versions_dir(install: &Path) -> PathBuf {
    install.join(VERSIONS_DIR)
}

/// `<install>/versions/<name>` — one release's directory.
pub fn version_dir(install: &Path, name: &str) -> PathBuf {
    versions_dir(install).join(name)
}

/// `<install>/versions/<name>/summrise-device.exe`.
pub fn version_exe(install: &Path, name: &str) -> PathBuf {
    version_dir(install, name).join(APP_EXE)
}

/// `<install>/versions/<name>/summrise-device.json`.
pub fn version_sidecar(install: &Path, name: &str) -> PathBuf {
    version_dir(install, name).join(VERSION_SIDECAR)
}

/// `<install>/current.txt`.
pub fn current_pointer(install: &Path) -> PathBuf {
    install.join(CURRENT_POINTER)
}

/// `<install>/previous.txt`.
pub fn previous_pointer(install: &Path) -> PathBuf {
    install.join(PREVIOUS_POINTER)
}

/// `<install>/baseline` — the parent of the three generations.
pub fn baseline_dir(install: &Path) -> PathBuf {
    install.join(BASELINE_DIR)
}

/// `<install>/baseline/<generation>` — one generation directory.
pub fn generation_dir(install: &Path, generation: &str) -> PathBuf {
    baseline_dir(install).join(generation)
}

/// `<install>/baseline/<generation>/summrise-device.exe`.
pub fn generation_exe(install: &Path, generation: &str) -> PathBuf {
    generation_dir(install, generation).join(APP_EXE)
}

/// `<install>/baseline/<generation>/baseline.json`.
pub fn generation_sidecar(install: &Path, generation: &str) -> PathBuf {
    generation_dir(install, generation).join(BASELINE_SIDECAR)
}

/// `<install>/baseline/current/summrise-device.exe` — the trusted copy the launcher repairs from.
pub fn baseline_exe(install: &Path) -> PathBuf {
    generation_exe(install, CURRENT_DIR)
}

/// `<install>/baseline/current/baseline.json` — the signed facts about the current baseline.
pub fn baseline_sidecar(install: &Path) -> PathBuf {
    generation_sidecar(install, CURRENT_DIR)
}

/// `<install>/baseline/summrise-device.exe` — the pre-generation flat binary, migrated on install.
pub fn flat_exe(install: &Path) -> PathBuf {
    baseline_dir(install).join(APP_EXE)
}

/// `<install>/baseline/summrise-device.json` — the pre-generation flat sidecar.
pub fn flat_sidecar(install: &Path) -> PathBuf {
    baseline_dir(install).join(FLAT_SIDECAR)
}

/// `<install>/summrise-device.new.exe` — the staged artifact the app writes and the supervisor
/// validates (fix design F1/F3).
pub fn staged_exe(install: &Path) -> PathBuf {
    install.join("summrise-device.new.exe")
}

/// `<install>/summrise-device.new.json` — the signed facts about [`staged_exe`].
pub fn staged_sidecar(install: &Path) -> PathBuf {
    install.join("summrise-device.new.json")
}

/// `<install>/swap.request.json` — the app's request that the supervisor perform one swap. It is
/// written atomically by the app and removed by the supervisor after the result is written.
pub fn swap_request(install: &Path) -> PathBuf {
    install.join("swap.request.json")
}

/// `<install>/swap.result.json` — the supervisor's answer to [`swap_request`].
pub fn swap_result(install: &Path) -> PathBuf {
    install.join("swap.result.json")
}

/// `<install>/repair.log` — one JSON line per restore from the baseline (I3).
///
/// The launcher is its only writer. The app reads it at start and records the offset in the state
/// document; it is the machine evidence that a repair actually happened.
pub fn repair_log(install: &Path) -> PathBuf {
    install.join(REPAIR_LOG)
}

/// The repair log's file name inside the install root.
pub const REPAIR_LOG: &str = "repair.log";

/// `<data>/token` — the install token, minted by `--install-service` if absent and read by the app.
pub fn install_token(data: &Path) -> PathBuf {
    data.join("token")
}

/// `<data>/app.pid` — the running app child, written by the supervisor before a health probe.
pub fn app_pid_file(data: &Path) -> PathBuf {
    data.join("app.pid")
}

/// `<data>/launcher.pid` — the console supervisor. The service has no pid file: the SCM owns it.
pub fn launcher_pid_file(data: &Path) -> PathBuf {
    data.join("launcher.pid")
}

/// `<data>/console.json` — the deployment link `--install-service` / `run` persist for the app.
///
/// It travels with the install token rather than with the launcher's own directory: the app is
/// started from `--data`, so that is the one directory both processes already agree on. The legacy
/// file name is kept on purpose (Q2): S5 P4 retired the console link and its fields, not the file.
pub fn console_link(data: &Path) -> PathBuf {
    data.join(CONSOLE_FILE)
}

/// The deployment link's legacy file name inside the data directory (kept until C5e renames it).
pub const CONSOLE_FILE: &str = "console.json";

//! The candidate probe: a private data copy, a scratch port and two health answers.
//!
//! Extracted from `lib.rs` (fifth split cut): before a new version is committed, a candidate runs
//! against a copy of the data directory on a scratch loopback port and must answer health twice
//! ([`probe_candidate`]). [`RUNNING_APP_FILES`] is the one place the entries the live app owns are
//! spelled. Every public item is re-exported from the crate root, so public paths are unchanged.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::{now_ms, wait_healthy, Config, Version, CANDIDATE_HEALTH_TIMEOUT};

/// The entries under `<data>` that a **running process owns**, which a candidate probe must not
/// copy.
///
/// The probe gives a candidate a private copy of the data directory so it can start on a scratch
/// port without touching the live tree. Five entries must stay behind, because they describe or
/// belong to a process that is still serving — copying them either cannot work or would make the
/// candidate believe it inherited the live app's identity:
///
/// - `device.lock` — `device/device/src/lock.rs` (`LOCK_FILE`). The serving app opens it and holds
///   an **exclusive OS lock** (`LockFileEx` on Windows) for its whole lifetime. On Windows that lock
///   is mandatory: a read of the file fails with "another program has locked a part of the file"
///   (os error 33), which is exactly how every upgrade was refused before 2026-11-05. The candidate
///   must create its own lock instead.
/// - `device.pid` — `device/device/src/lock.rs` (`PID_FILE`). It names the process holding the lock.
///   A copy would claim the live app's pid for a candidate that is a different process, so a refusal
///   or a diagnostic would name the wrong one. The candidate writes its own when it takes its lock.
/// - `device.port` — `device/device/src/main.rs` writes it after binding. It is the discovery file
///   the tray and browser helper read to find the **live** app's port; the candidate binds a scratch
///   port and writes its own, so a copy would be a stale fact about another process (and the
///   candidate overwrites it anyway). The candidate writes its own.
/// - `restarts.jsonl` — `device/device/src/restarts.rs` (`FILE`). It is the serving app's boot
///   journal, rewritten at every boot. Copying it would give the candidate boot records from another
///   process (with the live app's pids and versions); the candidate starts with its own journal.
/// - `chrome-profile` — the running browser engine's profile directory (`device/device/src/
///   capabilities/browser.rs`; `chrome-headless-shell.exe` holds Windows mandatory locks on files
///   such as `Default/Cookies` while it serves). Copying it fails an upgrade with `os error 32`
///   even though a candidate probe only needs to answer health; the candidate creates its own
///   profile lazily and never uses the live profile during the probe. Skipping the whole directory
///   also keeps a multi-hundred-megabyte profile out of the temporary copy.
///
/// Only entries at the root of `<data>` are skipped: the same names deeper in the tree belong to a
/// plugin or a workspace, not to the app. The list is the one place these five names are spelled;
/// the probe copy and its tests both read it.
pub const RUNNING_APP_FILES: [&str; 5] = [
    "device.lock",
    "device.pid",
    "device.port",
    "restarts.jsonl",
    "chrome-profile",
];

/// Whether `name` is a data-directory entry owned by the running app ([`RUNNING_APP_FILES`]).
pub fn is_running_app_file(name: &std::ffi::OsStr) -> bool {
    RUNNING_APP_FILES
        .iter()
        .any(|owned| name == std::ffi::OsStr::new(owned))
}

/// The OS effects a candidate probe needs, so the probe itself stays testable on Linux.
///
/// The shipped implementation starts the real candidate and keeps its `Child`; a test supplies a
/// peer that serves two health answers. The probe owns the scratch directory and the port; the host
/// only starts and stops the process.
pub trait CandidateHost {
    /// Start `version` against `config` — a scratch data directory and a scratch port — and return
    /// its pid.
    fn start(&self, config: &Config, version: &Version) -> Result<u32, String>;

    /// Stop the candidate [`CandidateHost::start`] returned. Called on success and on failure.
    fn stop(&self, config: &Config, pid: u32);
}

/// Start `version` on a scratch port with a copy of the data directory, require two matching health
/// answers, and kill it. The live child keeps serving the old version for the whole check.
///
/// The copy excludes [`RUNNING_APP_FILES`] so the probe works while the serving app holds its lock.
/// A missing live data directory is an empty probe directory (a fresh install has none).
pub fn probe_candidate(
    config: &Config,
    version: &Version,
    host: &dyn CandidateHost,
) -> Result<(), String> {
    let scratch = scratch_dir(&version.name);
    let scratch_data = scratch.join("data");
    let port = free_loopback_port()?;
    let result = (|| -> Result<(), String> {
        copy_probe_data(&config.data, &scratch_data)?;
        let scratch_config = Config {
            install: config.install.clone(),
            data: scratch_data,
            port,
        };
        let pid = host.start(&scratch_config, version)?;
        let healthy = wait_healthy(
            port,
            &version.sidecar.version,
            pid,
            CANDIDATE_HEALTH_TIMEOUT,
            || false,
        );
        host.stop(&scratch_config, pid);
        if healthy {
            Ok(())
        } else {
            Err(format!(
                "version {} (pid {pid}) did not answer /api/health twice within {} s on scratch port {port}",
                version.name,
                CANDIDATE_HEALTH_TIMEOUT.as_secs()
            ))
        }
    })();
    if let Err(error) = fs::remove_dir_all(&scratch) {
        if error.kind() != io::ErrorKind::NotFound {
            eprintln!(
                "launch: warning: cannot remove the probe directory {}: {error}",
                scratch.display()
            );
        }
    }
    result
}

/// A fresh probe directory under the OS temp: outside the install, so a probe can never touch a
/// version directory or the live data.
fn scratch_dir(version: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "summrise-candidate-{}-{}-{nonce}-{version}",
        std::process::id(),
        now_ms()
    ))
}

/// Copy the live data directory for the probe, minus [`RUNNING_APP_FILES`].
///
/// The candidate must not write the real `<data>`: state, the install token and the rollback memory
/// all live there. Entries that are neither a regular file nor a directory (a symlink, a device) are
/// skipped rather than followed.
pub fn copy_probe_data(from: &Path, to: &Path) -> Result<(), String> {
    // On Windows a copied file inherits the destination directory's DACL, not the source's
    // protected one. A live data directory holds `identity.key` (and the install token), and the
    // candidate refuses an identity whose DACL lets anyone but SYSTEM/Administrators read it. The
    // probe copy therefore lives under a protected directory *before* the first file is copied, so
    // every copied credential inherits the same protected ACL the live tree carries. Without this
    // a same-root reinstall fails its candidate probe on the existing identity.key.
    #[cfg(windows)]
    {
        fs::create_dir_all(to).map_err(|error| {
            format!(
                "cannot create the probe data directory {}: {error}",
                to.display()
            )
        })?;
        summrise_winsec::protect_dir(to).map_err(|error| {
            format!(
                "cannot protect the probe data directory {}: {error}",
                to.display()
            )
        })?;
    }
    copy_data_dir(from, to, true)
}

fn copy_data_dir(from: &Path, to: &Path, at_root: bool) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|error| {
        format!(
            "cannot create the probe data directory {}: {error}",
            to.display()
        )
    })?;
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "cannot read the data directory {}: {error}",
                from.display()
            ));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!("cannot read the data directory {}: {error}", from.display())
        })?;
        if at_root && is_running_app_file(&entry.file_name()) {
            continue;
        }
        let target = to.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", entry.path().display()))?;
        if file_type.is_dir() {
            copy_data_dir(&entry.path(), &target, false)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &target)
                .map_err(|error| format!("cannot copy {}: {error}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Reserve a loopback port for the candidate: bind port 0, read what the kernel chose, release it.
fn free_loopback_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("cannot reserve a scratch port: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("cannot read the scratch port: {error}"))?
        .port();
    drop(listener);
    Ok(port)
}

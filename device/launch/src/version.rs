//! The versioned install: inspect a version, locate the app, and stage/commit/install one.
//!
//! Extracted from `lib.rs` (fourth split cut): a version is one signed directory under
//! `versions/`, selected by the pointer; this module proves it (`inspect_version`), resolves it
//! into an [`AppLocation`], and owns the lifecycle that writes a new one (`prepare_version`,
//! `commit_version`, `install_version`, `install_version_and_restart`). Every public item is
//! re-exported from the crate root, so public paths are unchanged.

use std::fs;
use std::io;
use std::path::Path;

use crate::{
    app_exe, copy_file_synced, current_pointer, is_sha256_hex, load_sidecar, note_legacy_install,
    previous_pointer, read_current_pointer, read_previous_pointer, remove_pointer,
    resolve_baseline, save_sidecar, sha256_file, stage_migration_version, validate_version_name,
    verify_any_signature, version_dir, version_exe, version_sidecar, write_current_pointer,
    write_previous_pointer, AppLocation, BaselineChoice, Config, MigrationHost, Pointer,
    StagedPair, Version, LAUNCHER_PUBKEY_HEX, PLACEHOLDER_PUBKEY_HEX, RELEASE_PUBKEY_HEX,
};

/// Inspect one version directory: the pair present, the sidecar parses, the binary hashes to it,
/// and (in a keyed build) the sidecar is signed by one of the keys this build trusts.
///
/// The supervisor calls this at every start rather than trusting the pointer: the pointer chooses a
/// directory, and the directory is re-proven against its own sidecar before its bytes are executed.
pub fn inspect_version(install: &Path, name: &str) -> Result<Version, String> {
    validate_version_name(name).map_err(|error| format!("refusing version {name:?}: {error}"))?;
    let dir = version_dir(install, name);
    if !dir.is_dir() {
        return Err(format!(
            "the current pointer names version {name:?}, but its version directory {} is missing",
            dir.display()
        ));
    }
    // A pointer is a name, not an indirection: a version directory or binary that is a link could
    // redirect the supervisor to bytes no sidecar in this install describes.
    let dir_link = fs::symlink_metadata(&dir)
        .map_err(|error| format!("cannot inspect {}: {error}", dir.display()))?;
    if dir_link.file_type().is_symlink() {
        return Err(format!(
            "the version directory {} is a symbolic link; refusing to run through it",
            dir.display()
        ));
    }
    let sidecar_path = version_sidecar(install, name);
    let sidecar = load_sidecar(&sidecar_path).map_err(|error| {
        format!(
            "the sidecar of version {name:?} at {} is unusable: {error}",
            sidecar_path.display()
        )
    })?;
    if !is_sha256_hex(&sidecar.sha256) {
        return Err(format!(
            "the sidecar of version {name:?} has a sha256 that is not 64 hex characters: {:?}",
            sidecar.sha256
        ));
    }
    let exe = version_exe(install, name);
    let metadata = match fs::symlink_metadata(&exe) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "the binary of version {name:?} is missing ({})",
                exe.display()
            ));
        }
        Err(error) => {
            return Err(format!(
                "the binary of version {name:?} ({}) is unreadable: {error}",
                exe.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "the binary of version {name:?} ({}) is a symbolic link; refusing to run it",
            exe.display()
        ));
    }
    if !metadata.is_file() {
        return Err(format!(
            "the binary of version {name:?} ({}) is not a regular file",
            exe.display()
        ));
    }
    if metadata.len() == 0 {
        return Err(format!(
            "the binary of version {name:?} ({}) is zero-length",
            exe.display()
        ));
    }
    match sha256_file(&exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(hash) => {
            return Err(format!(
                "the binary of version {name:?} ({}) hashes to {hash}, not the sidecar's {}",
                exe.display(),
                sidecar.sha256
            ));
        }
        Err(error) => {
            return Err(format!(
                "the binary of version {name:?} ({}) cannot be hashed: {error}",
                exe.display()
            ));
        }
    }
    if !(LAUNCHER_PUBKEY_HEX == PLACEHOLDER_PUBKEY_HEX
        && RELEASE_PUBKEY_HEX == PLACEHOLDER_PUBKEY_HEX)
    {
        verify_any_signature(&sidecar, &[LAUNCHER_PUBKEY_HEX, RELEASE_PUBKEY_HEX]).map_err(
            |error| format!("the sidecar of version {name:?} is not signed by this build: {error}"),
        )?;
    }
    Ok(Version {
        name: name.to_string(),
        dir,
        exe,
        sidecar_path,
        sidecar,
    })
}

/// Resolve the app to start: `current.txt` first, the pre-versioned flat app when it is absent.
///
/// A pointer that is present but names a missing or inconsistent directory is an **error**, not a
/// silent fallback: falling back to an older flat binary would serve a build nobody chose. The
/// supervisor turns that error into a failed start, and two of those roll the pointer back to
/// `previous.txt`.
pub fn locate_app(install: &Path) -> Result<AppLocation, String> {
    match read_current_pointer(install) {
        Pointer::Version(name) => inspect_version(install, &name).map(AppLocation::Version),
        Pointer::Missing => {
            note_legacy_install(install);
            match resolve_baseline(install) {
                BaselineChoice::Current(baseline) | BaselineChoice::Previous(baseline) => {
                    Ok(AppLocation::Legacy {
                        exe: app_exe(install),
                        baseline,
                    })
                }
                BaselineChoice::NeedsHuman(reason) => Err(reason),
            }
        }
        Pointer::Invalid(reason) => Err(format!(
            "{} is unusable: {reason}",
            current_pointer(install).display()
        )),
    }
}

/// What one successful switch produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledVersion {
    /// The version directory now named by `current.txt`.
    pub version: Version,
    /// The version directory that was current before the switch, if one was recorded.
    pub previous: Option<String>,
}

/// Proves a candidate version can serve before the pointer names it.
///
/// The shipped implementation (in the Windows half) starts the candidate on a scratch port with a
/// copy of the data directory, requires two matching `/api/health` answers and kills it. Tests and
/// non-Windows builds supply their own; the install transaction only needs the verdict.
pub trait VersionProbe {
    /// How a candidate proves it can serve. Returning `Ok` is the permission to make it current.
    fn probe(&self, config: &Config, version: &Version) -> Result<(), String>;
}

/// Put a verified pair into `<install>/versions/<name>`, publishing a fresh directory only once
/// complete, without overwriting a version that is already there.
///
/// A version directory is immutable once it exists: the same bytes may be reused (an installer
/// re-run), but different bytes are refused. Overwriting is exactly the failure this layout exists
/// to remove — a running image must never be replaced under its process.
fn stage_version(install: &Path, name: &str, pair: &StagedPair) -> Result<Version, String> {
    validate_version_name(name)?;
    let dir = version_dir(install, name);
    let exe = version_exe(install, name);
    let sidecar_path = version_sidecar(install, name);

    if dir.exists() {
        let metadata = fs::symlink_metadata(&dir)
            .map_err(|error| format!("cannot inspect {}: {error}", dir.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "the version directory {} is a symbolic link; refusing to write through it",
                dir.display()
            ));
        }
    }

    if !dir.exists() {
        return stage_migration_version(install, name, pair);
    } else {
        if !dir.is_dir() {
            return Err(format!(
                "{} exists and is not a version directory",
                dir.display()
            ));
        }
        // Refuse incompatible existing components before filling a missing slot with candidate bytes.
        let exe_exists = exe.exists();
        if exe_exists {
            let existing = sha256_file(&exe).map_err(|error| {
                format!(
                    "cannot hash the installed version {}: {error}",
                    exe.display()
                )
            })?;
            if !existing.eq_ignore_ascii_case(&pair.sidecar.sha256) {
                return Err(format!(
                    "version {name:?} is already installed at {} with different bytes; refusing \
                     to overwrite a version directory that may be running",
                    exe.display()
                ));
            }
        }
        let sidecar_exists = sidecar_path.exists();
        if sidecar_exists {
            let on_disk = load_sidecar(&sidecar_path).map_err(|error| {
                format!("the existing sidecar of version {name:?} is unusable: {error}")
            })?;
            if on_disk.version != pair.sidecar.version
                || !on_disk.sha256.eq_ignore_ascii_case(&pair.sidecar.sha256)
            {
                return Err(format!(
                    "version {name:?} is already installed with a different sidecar at {}; \
                     refusing to rewrite it",
                    sidecar_path.display()
                ));
            }
        }
        if !exe_exists {
            copy_file_synced(&pair.exe, &exe).map_err(|error| {
                format!("cannot copy the candidate into {}: {error}", exe.display())
            })?;
        }
        if !sidecar_exists {
            save_sidecar(&sidecar_path, &pair.sidecar).map_err(|error| {
                format!(
                    "cannot write the version sidecar {}: {error}",
                    sidecar_path.display()
                )
            })?;
        }
    }

    // Probe and switch the bytes that are on disk, not the ones that were in memory when the pair
    // was verified. `inspect_version` re-hashes the directory we are about to name.
    inspect_version(install, name)
}

/// Verify, stage, and health-check a candidate; the pointer is not touched.
///
/// This is the half of the transaction that is safe while the old version runs: the candidate is
/// copied into its own directory and started on a scratch port, and the live service is not
/// stopped. [`commit_version`] is the one step that changes what boots.
pub fn prepare_version(
    config: &Config,
    name: &str,
    pair: &StagedPair,
    probe: &dyn VersionProbe,
) -> Result<Version, String> {
    let version = stage_version(&config.install, name, pair)?;
    probe.probe(config, &version).map_err(|error| {
        format!(
            "version {} failed its health check and was not made current: {error}",
            version.name
        )
    })?;
    Ok(version)
}

/// Point `current.txt` at a version that has already passed its probe.
///
/// The previous name is written first, atomically, so a crash between the two writes leaves the old
/// pointer in charge with the rollback target already recorded. `previous.txt` is only changed when
/// the current name changes; reinstalling the same version keeps the older rollback target.
pub fn commit_version(install: &Path, version: &Version) -> Result<InstalledVersion, String> {
    let on_disk = inspect_version(install, &version.name)?;
    if on_disk.sidecar.version != version.sidecar.version
        || !on_disk
            .sidecar
            .sha256
            .eq_ignore_ascii_case(&version.sidecar.sha256)
    {
        return Err(format!(
            "version {} changed between its health check and the switch; refusing to point at it",
            version.name
        ));
    }

    let previous = match read_current_pointer(install) {
        Pointer::Version(old) if old == version.name => match read_previous_pointer(install) {
            Pointer::Version(previous) => Some(previous),
            _ => None,
        },
        Pointer::Version(old) => {
            write_previous_pointer(install, &old).map_err(|error| {
                format!(
                    "cannot record {} before the switch: {error}",
                    previous_pointer(install).display()
                )
            })?;
            Some(old)
        }
        Pointer::Missing | Pointer::Invalid(_) => {
            remove_pointer(&previous_pointer(install)).map_err(|error| {
                format!(
                    "cannot clear the stale {} before the switch: {error}",
                    previous_pointer(install).display()
                )
            })?;
            None
        }
    };

    write_current_pointer(install, &version.name).map_err(|error| {
        format!(
            "cannot write {}: {error}",
            current_pointer(install).display()
        )
    })?;
    Ok(InstalledVersion {
        version: on_disk,
        previous,
    })
}

/// The whole switch: verify-and-stage-and-probe, then point `current.txt` at the candidate.
///
/// Any failure before the final rename leaves the pointer exactly as it was.
pub fn install_version(
    config: &Config,
    name: &str,
    pair: &StagedPair,
    probe: &dyn VersionProbe,
) -> Result<InstalledVersion, String> {
    let version = prepare_version(config, name, pair, probe)?;
    commit_version(&config.install, &version)
}

/// The whole switch when the process must follow the pointer: install, restart the owner, and
/// require the restarted process to report the version that was just made current.
///
/// [`install_version`] is pointer-only by design: it proves the candidate on a scratch port and
/// moves `current.txt`, but the process already serving keeps the version it booted. An install
/// that stops there leaves `current.txt` naming `name` while `/api/health` still names the old
/// version. This function adds the missing half through [`MigrationHost`] — the seam
/// `--migrate-layout` already uses for "restart, then require two matching health answers" — so
/// the Windows half supplies only the SCM/child effects.
///
/// The order is the contract:
///
/// 1. stage and probe the candidate; no pointer, no restart on failure;
/// 2. commit `current.txt` (and `previous.txt`), so the restart boots the new version;
/// 3. restart the owner and require the restarted process to answer `/api/health` with
///    `name`'s sidecar version.
///
/// A failure in steps 2 or 3 is an error, but the pointers are deliberately left where step 2 put
/// them: `current.txt` names `name`, `previous.txt` names the version it replaced, and that
/// version's directory is untouched. The operator can therefore roll back with one pointer write,
/// and the old version is still on disk to boot.
pub fn install_version_and_restart(
    config: &Config,
    name: &str,
    pair: &StagedPair,
    probe: &dyn VersionProbe,
    host: &dyn MigrationHost,
) -> Result<InstalledVersion, String> {
    let installed = install_version(config, name, pair, probe)?;
    let version = installed.version.sidecar.version.clone();
    let rollback = match installed.previous.as_deref() {
        Some(previous) => format!(
            "{} still names {previous} for a rollback",
            previous_pointer(&config.install).display()
        ),
        None => "there was no previous version to roll back to".to_string(),
    };
    let pid = host.restart(config).map_err(|error| {
        format!(
            "version {version} is current in {}, but the owner could not be restarted: {error}; \
             {rollback}",
            current_pointer(&config.install).display()
        )
    })?;
    host.require_healthy(config, &version, pid)
        .map_err(|error| {
            format!(
                "version {version} is current in {}, but the restarted process did not report it: \
             {error}; {rollback}",
                current_pointer(&config.install).display()
            )
        })?;
    Ok(installed)
}

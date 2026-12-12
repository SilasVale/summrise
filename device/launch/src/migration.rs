//! The one-time migration from a flat install to versioned directories.
//!
//! Extracted from `lib.rs` (sixth split cut): a pre-versioned install keeps its app at
//! `<install>/summrise-device.exe`; [`migrate_layout`] moves that pair into `versions/<name>/` and
//! points `current.txt` at it, with the old flat files left as the baseline. Every public item is
//! re-exported from the crate root, so public paths are unchanged.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::{
    app_exe, copy_file_synced, current_pointer, inspect_version, is_sha256_hex, load_sidecar,
    read_current_pointer, remove_pointer, resolve_baseline, resolve_baseline_signed_with,
    save_sidecar, sha256_file, sync_dir, validate_version_name, verify_any_signature, version_dir,
    version_exe, version_sidecar, versions_dir, write_current_pointer, BaselineChoice, Config,
    Pointer, Sidecar, StagedPair, Version, APP_EXE, PLACEHOLDER_PUBKEY_HEX, VERSION_SIDECAR,
};

/// What [`migrate_layout`] found, or did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Migration {
    /// `<install>/current.txt` already exists: the machine has been migrated. Nothing was touched,
    /// so the installer can call the mode on every launch.
    AlreadyMigrated {
        /// What the pointer said when it was found; reported, never repaired here.
        current: Pointer,
    },
    /// The flat install now boots from `versions/<name>/`, named by `current.txt`.
    Migrated {
        /// The version directory the pointer names.
        version: Version,
    },
}

/// The OS effects `--migrate-layout` needs: the launcher core stays testable on Linux.
///
/// The Windows implementation stops the service (or the console supervisor) and starts it again
/// from whatever `current.txt` now names; the tests implement this with a counter.
pub trait MigrationHost {
    /// Stop the install's running app and start it again from the layout the install now has.
    ///
    /// Returns the pid of the new child, so the health probe can require that exact process.
    fn restart(&self, config: &Config) -> Result<u32, String>;

    /// Require two matching `/api/health` answers from `pid` reporting `version`.
    ///
    /// [`crate::HEALTH_CONSECUTIVE_PROBES`] consecutive answers are the rule, exactly as `--apply` uses.
    fn require_healthy(&self, config: &Config, version: &str, pid: u32) -> Result<(), String>;
}

/// `--migrate-layout`: turn a pre-versioned flat install into `versions/<name>/` + `current.txt`.
///
/// The one-way, one-time move the installer makes on a machine that still runs
/// `<install>/summrise-device.exe` repaired from `baseline/current`:
///
/// 1. a `current.txt` already there means the migration happened; report it and change nothing;
/// 2. take the flat binary and a trusted sidecar (the installer's `--sidecar`, else the baseline
///    generation the launcher already verifies) and copy both into `versions/<version>/` through a
///    temporary directory, so a half-written version is never named;
/// 3. write `current.txt` (temp file + rename; no `previous.txt`: the first migration has no older
///    version to return to);
/// 4. restart the owner and require two matching `/api/health` answers.
///
/// A failure after step 3 removes the pointer again and restarts the flat layout, so a machine
/// whose new layout cannot serve stays on the layout it had. The flat exe and baseline are never
/// removed: they are the fallback for one release.
pub fn migrate_layout(
    config: &Config,
    installer_sidecar: Option<&Path>,
    pubkeys_hex: &[&str],
    host: &dyn MigrationHost,
) -> Result<Migration, String> {
    let install = &config.install;
    let pointer = current_pointer(install);
    if pointer.exists() {
        return Ok(Migration::AlreadyMigrated {
            current: read_current_pointer(install),
        });
    }

    let (sidecar, sidecar_path) = migration_sidecar(install, installer_sidecar, pubkeys_hex)?;
    let name = sidecar.version.clone();
    validate_version_name(&name).map_err(|error| {
        format!("the sidecar's version {name:?} cannot name a version directory: {error}")
    })?;
    let source = app_exe(install);
    if !source.is_file() {
        return Err(format!(
            "the flat app {} is missing; the supervisor repairs it at its next start, so the \
             migration is refused rather than writing a version directory from nothing",
            source.display()
        ));
    }
    match sha256_file(&source) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(hash) => {
            return Err(format!(
                "the flat app {} hashes to {hash}, not the trusted sidecar's {}; refusing to \
                 promote bytes the sidecar does not describe",
                source.display(),
                sidecar.sha256
            ))
        }
        Err(error) => {
            return Err(format!(
                "cannot hash the flat app {}: {error}",
                source.display()
            ))
        }
    }

    let pair = StagedPair {
        exe: source,
        sidecar_path,
        sidecar,
    };
    let version = stage_migration_version(install, &name, &pair)?;
    write_current_pointer(install, &name).map_err(|error| {
        format!(
            "the version directory is ready, but {} could not be written: {error}; the flat \
             layout is still in charge",
            pointer.display()
        )
    })?;

    let switched = (|| -> Result<(), String> {
        let pid = host.restart(config)?;
        host.require_healthy(config, &version.sidecar.version, pid)
    })();
    match switched {
        Ok(()) => Ok(Migration::Migrated { version }),
        Err(reason) => {
            // The machine must stay on the layout it had. The pointer is the one fact that made
            // the new layout boot, so it goes first; the restart then brings the flat app back.
            let removal = remove_pointer(&pointer);
            let fallback = host.restart(config);
            let mut message = format!(
                "{reason}; {} was removed so the flat layout stays in charge",
                pointer.display()
            );
            if let Err(error) = removal {
                message.push_str(&format!(
                    "; CRITICAL: {} could not be removed ({error}), so the unproven version may be booted",
                    pointer.display()
                ));
            }
            match fallback {
                Ok(_) => message.push_str(" and the flat app was started again"),
                Err(error) => message.push_str(&format!(
                    "; CRITICAL: the flat app could not be started again ({error})"
                )),
            }
            Err(message)
        }
    }
}

/// The sidecar a migration trusts, and where it was read.
///
/// The installer's `--sidecar` wins when it passed one; otherwise the baseline generation the
/// supervisor already boots from is the trusted description of the flat binary. Either way the
/// signature must verify with a key this build carries before the sidecar can name a version.
fn migration_sidecar(
    install: &Path,
    installer_sidecar: Option<&Path>,
    pubkeys_hex: &[&str],
) -> Result<(Sidecar, PathBuf), String> {
    if let Some(path) = installer_sidecar {
        let sidecar = load_sidecar(path).map_err(|error| {
            format!(
                "cannot read the installer's sidecar {}: {error}",
                path.display()
            )
        })?;
        verify_migration_signature(&sidecar, pubkeys_hex).map_err(|error| {
            format!(
                "the installer's sidecar {} is not trusted: {error}",
                path.display()
            )
        })?;
        return Ok((sidecar, path.to_path_buf()));
    }

    let keyed = pubkeys_hex.iter().any(|key| *key != PLACEHOLDER_PUBKEY_HEX);
    let choice = if keyed {
        resolve_baseline_signed_with(install, pubkeys_hex)
    } else {
        // An unkeyed build cannot check a signature; the hash-consistent baseline is the whole
        // answer, exactly as `resolve_baseline` treats it for every other reader.
        resolve_baseline(install)
    };
    match choice {
        BaselineChoice::Current(baseline) | BaselineChoice::Previous(baseline) => {
            Ok((baseline.sidecar, baseline.sidecar_path))
        }
        BaselineChoice::NeedsHuman(reason) => {
            Err(format!("cannot migrate the flat install: {reason}"))
        }
    }
}

/// Verify a migration sidecar, unless this build carries no key at all.
fn verify_migration_signature(sidecar: &Sidecar, pubkeys_hex: &[&str]) -> Result<(), String> {
    if !pubkeys_hex.iter().any(|key| *key != PLACEHOLDER_PUBKEY_HEX) {
        return Ok(());
    }
    verify_any_signature(sidecar, pubkeys_hex)
}

/// Create one fresh directory with an unpredictable name under `parent`.
///
/// The same `RandomState` nonce and `create_new` discipline as [`crate::create_temp_sibling`], for a
/// directory: a migration is built here and renamed into `versions/<name>` only when complete.
fn create_temp_dir(parent: &Path, tag: &str) -> io::Result<PathBuf> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    for _ in 0..16 {
        let nonce = RandomState::new().build_hasher().finish();
        let directory = parent.join(format!(".{tag}.{nonce:016x}.tmp"));
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "cannot create a temporary directory under {} after 16 attempts",
            parent.display()
        ),
    ))
}

/// Reuse a version directory that already exists, or refuse because it is not the same release.
///
/// A version directory is immutable once named: the migration is allowed to find its own earlier
/// attempt (or the device's stager having put the same release there) and reuse it, but different
/// bytes are never written over a directory a running process may be executing.
fn reuse_existing_version(
    install: &Path,
    name: &str,
    sidecar: &Sidecar,
) -> Result<Version, String> {
    let dir = version_dir(install, name);
    let metadata = fs::symlink_metadata(&dir)
        .map_err(|error| format!("cannot inspect {}: {error}", dir.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "version {name:?} already exists at {} as a symbolic link; refusing to write through it",
            dir.display()
        ));
    }
    if !metadata.is_dir() {
        return Err(format!(
            "version {name:?} already exists at {} and is not a directory",
            dir.display()
        ));
    }
    let exe = version_exe(install, name);
    match sha256_file(&exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(_) => {
            return Err(format!(
                "version {name:?} is already installed at {} with different bytes; refusing to \
                 overwrite a version directory that may be running",
                exe.display()
            ))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "version {name:?} already exists at {} without {}, so it is not a complete \
                 version; refusing to overwrite it",
                dir.display(),
                APP_EXE
            ))
        }
        Err(error) => {
            return Err(format!(
            "version {name:?} is already installed at {} but its binary cannot be read: {error}",
            exe.display()
        ))
        }
    }
    let on_disk = load_sidecar(&version_sidecar(install, name)).map_err(|error| {
        format!(
            "version {name:?} is already installed at {} but its sidecar is unusable: {error}",
            dir.display()
        )
    })?;
    if on_disk.version != sidecar.version || !on_disk.sha256.eq_ignore_ascii_case(&sidecar.sha256) {
        return Err(format!(
            "version {name:?} is already installed with a different sidecar at {}; refusing to \
             rewrite it",
            version_sidecar(install, name).display()
        ));
    }
    inspect_version(install, name)
}

/// Copy a verified flat pair into `versions/<name>` through a temporary directory, then rename it.
///
/// The rename is the only step that makes the directory visible, so a kill leaves either no
/// `versions/<name>` or a complete one. An existing directory with the same bytes is reused; one
/// with different bytes is a refusal, never an overwrite.
pub(crate) fn stage_migration_version(
    install: &Path,
    name: &str,
    pair: &StagedPair,
) -> Result<Version, String> {
    validate_version_name(name)?;
    if !is_sha256_hex(&pair.sidecar.sha256) {
        return Err(format!(
            "the trusted sidecar's sha256 is not 64 hex characters: {:?}",
            pair.sidecar.sha256
        ));
    }
    let versions = versions_dir(install);
    fs::create_dir_all(&versions).map_err(|error| {
        format!(
            "cannot create the versions directory {}: {error}",
            versions.display()
        )
    })?;
    let target = version_dir(install, name);
    if target.exists() {
        return reuse_existing_version(install, name, &pair.sidecar);
    }

    let staging = create_temp_dir(&versions, "migrating").map_err(|error| {
        format!(
            "cannot create a staging directory under {}: {error}",
            versions.display()
        )
    })?;
    let built = (|| -> Result<(), String> {
        save_sidecar(&staging.join(VERSION_SIDECAR), &pair.sidecar).map_err(|error| {
            format!(
                "cannot write the version sidecar in {}: {error}",
                staging.display()
            )
        })?;
        let staged_exe = staging.join(APP_EXE);
        copy_file_synced(&pair.exe, &staged_exe).map_err(|error| {
            format!(
                "cannot copy {} into {}: {error}",
                pair.exe.display(),
                staging.display()
            )
        })?;
        match sha256_file(&staged_exe) {
            Ok(hash) if hash.eq_ignore_ascii_case(&pair.sidecar.sha256) => Ok(()),
            Ok(hash) => Err(format!(
                "the copied version binary hashes to {hash}, not the sidecar's {}",
                pair.sidecar.sha256
            )),
            Err(error) => Err(format!(
                "cannot hash the copied version binary {}: {error}",
                staged_exe.display()
            )),
        }?;
        sync_dir(&staging).map_err(|error| format!("cannot flush {}: {error}", staging.display()))
    })();
    if let Err(error) = built {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    if let Err(error) = fs::rename(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        if target.exists() {
            // Another writer won the rename. Reuse its directory only when it is this release.
            return reuse_existing_version(install, name, &pair.sidecar).map_err(|conflict| {
                format!(
                    "cannot move the staged version into {}: {error}; {conflict}",
                    target.display()
                )
            });
        }
        return Err(format!(
            "cannot move the staged version into {}: {error}",
            target.display()
        ));
    }
    sync_dir(&versions).map_err(|error| {
        format!(
            "the version directory {} is in place but {} could not be flushed: {error}",
            target.display(),
            versions.display()
        )
    })?;
    inspect_version(install, name)
}

//! The baseline generations: resolve, seed, stage and repair.
//!
//! Extracted from `lib.rs` (second split cut): one baseline generation is a
//! signed exe+sidecar pair under `baseline/<generation>/`; this module owns
//! choosing the generation to boot (`resolve_baseline` and friends), seeding
//! or replacing `baseline/current` at install time (`ensure_baseline`), the
//! pending transaction a swap stages through (`stage_pending`,
//! `install_pending_over_app`, `commit_pending`), and restoring the app from
//! the chosen generation when it is missing or corrupt (`verify_or_restore`).
//! Every public item is re-exported from the crate root, so public paths are
//! unchanged.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{
    app_defect, app_exe, baseline_dir, copy_file_synced, copy_with_retry, flat_exe, flat_sidecar,
    generation_dir, generation_exe, generation_sidecar, is_sha256_hex, load_sidecar, now_ms,
    parse_pubkey, rename_with_retry, repair_log, save_sidecar, sha256_file, sync_dir,
    verify_signature, Restore, Sidecar, CURRENT_DIR, LAUNCHER_PUBKEY_HEX, PENDING_DIR,
    PLACEHOLDER_PUBKEY_HEX, PREVIOUS_DIR, RELEASE_PUBKEY_HEX, RESTORE_ATTEMPTS,
};

/// One baseline generation, already checked for shape and hash consistency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Baseline {
    /// Which directory this pair came from.
    pub generation: Generation,
    /// `<install>/baseline/<generation>/summrise-device.exe`.
    pub exe: PathBuf,
    /// `<install>/baseline/<generation>/baseline.json`.
    pub sidecar_path: PathBuf,
    /// The parsed, signed facts from that sidecar.
    pub sidecar: Sidecar,
}

/// The three generations of the baseline transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Generation {
    /// The pair that boots.
    Current,
    /// The pair a failed update returns to.
    Previous,
    /// A written but not yet proven candidate.
    Pending,
}

impl Generation {
    pub fn dir_name(self) -> &'static str {
        match self {
            Generation::Current => CURRENT_DIR,
            Generation::Previous => PREVIOUS_DIR,
            Generation::Pending => PENDING_DIR,
        }
    }

    /// The spelling used in human-facing diagnostics, including the supervisor's result file.
    pub fn label(self) -> &'static str {
        self.dir_name()
    }
}

/// What [`resolve_baseline`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BaselineChoice {
    /// `current` is a consistent pair; boot it.
    Current(Baseline),
    /// `current` is unusable, but `previous` is consistent; boot that and repair `current`.
    Previous(Baseline),
    /// Neither generation can be trusted; a human is needed.
    NeedsHuman(String),
}

/// Inspect one generation: both files present, the sidecar parses, and the binary hashes to the
/// sidecar's sha256. A signature is deliberately not re-checked here: a baseline pair was admitted
/// by [`validate_staged_pair`] before it was written, and this check must still be able to answer
/// for an install created by the installer rather than by a swap.
pub(crate) fn inspect_generation(
    install: &Path,
    generation: Generation,
) -> Result<Baseline, String> {
    let exe = generation_exe(install, generation.dir_name());
    let sidecar_path = generation_sidecar(install, generation.dir_name());
    let sidecar = load_sidecar(&sidecar_path).map_err(|error| {
        format!(
            "the {} baseline sidecar is unusable: {error}",
            generation.label()
        )
    })?;
    if !sidecar.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !is_sha256_hex(&sidecar.sha256)
    {
        return Err(format!(
            "the {} baseline sidecar's sha256 is not 64 hex characters: {:?}",
            generation.label(),
            sidecar.sha256
        ));
    }
    let metadata = match fs::metadata(&exe) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "the {} baseline binary is missing ({})",
                generation.label(),
                exe.display()
            ))
        }
        Err(error) => {
            return Err(format!(
                "the {} baseline binary {} is unreadable: {error}",
                generation.label(),
                exe.display()
            ))
        }
    };
    if !metadata.is_file() {
        return Err(format!(
            "the {} baseline binary {} is not a regular file",
            generation.label(),
            exe.display()
        ));
    }
    if metadata.len() == 0 {
        return Err(format!(
            "the {} baseline binary {} is zero-length",
            generation.label(),
            exe.display()
        ));
    }
    match sha256_file(&exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => Ok(Baseline {
            generation,
            exe,
            sidecar_path,
            sidecar,
        }),
        Ok(hash) => Err(format!(
            "the {} baseline binary {} hashes to {hash}, not the sidecar's {}",
            generation.label(),
            exe.display(),
            sidecar.sha256
        )),
        Err(error) => Err(format!(
            "the {} baseline binary {} cannot be hashed: {error}",
            generation.label(),
            exe.display()
        )),
    }
}

/// Resolve the generation to boot: `current`, then `previous`, never `pending`.
///
/// `pending` is not a candidate here by construction: a generation is only promoted by a health
/// probe, and a leftover `pending` is deleted unread at supervisor start.
pub fn resolve_baseline(install: &Path) -> BaselineChoice {
    // The baseline directory is the supervisor's own; an unkeyed build cannot check a signature at
    // all and says so by shipping the placeholder, which no real sidecar was signed with. The
    // hash-consistent check is then the whole answer, exactly as before this seam existed.
    if LAUNCHER_PUBKEY_HEX == PLACEHOLDER_PUBKEY_HEX && RELEASE_PUBKEY_HEX == PLACEHOLDER_PUBKEY_HEX
    {
        resolve_baseline_hash_only(install)
    } else {
        resolve_baseline_signed(install)
    }
}

/// [`resolve_baseline`] for a keyed build: a generation boots only when its sidecar verifies.
///
/// **TWO KEYS OWN THE BASELINE, NOT ONE.** The first generation is seeded by the installer and signed
/// with the launcher key; every generation after it is promoted from `summrise-device.new.json`, which
/// the *release* key signed and the supervisor verified at staging time. Checking only the launcher key
/// here (as the first version of this function did) made a committed update unbootable: at the next
/// supervisor start the new generation was called untrusted, the old one was restored over it, and a
/// second update in the same supervisor lifetime left both generations release-signed and nothing
/// bootable at all. Either key is this build's; a sidecar signed by neither is not.
pub fn resolve_baseline_signed(install: &Path) -> BaselineChoice {
    resolve_baseline_signed_with(install, &[LAUNCHER_PUBKEY_HEX, RELEASE_PUBKEY_HEX])
}

/// [`resolve_baseline_signed`] against an explicit list of keys — the test seam, and the form a build
/// with only one key embedded still works through.
pub fn resolve_baseline_signed_with(install: &Path, pubkeys_hex: &[&str]) -> BaselineChoice {
    let inspect = |generation: Generation| -> Result<Baseline, String> {
        let baseline = inspect_generation(install, generation)?;
        verify_any_signature(&baseline.sidecar, pubkeys_hex).map_err(|error| {
            format!(
                "the {} baseline is not signed by this build: {error}",
                generation.label()
            )
        })?;
        Ok(baseline)
    };
    match inspect(Generation::Current) {
        Ok(baseline) => BaselineChoice::Current(baseline),
        Err(current_error) => match inspect(Generation::Previous) {
            Ok(baseline) => BaselineChoice::Previous(baseline),
            Err(previous_error) => BaselineChoice::NeedsHuman(format!(
                "no baseline generation can be trusted: current: {current_error}; previous: {previous_error}"
            )),
        },
    }
}

/// The hash-consistent answer, for a build with no launcher key to check against.
fn resolve_baseline_hash_only(install: &Path) -> BaselineChoice {
    match inspect_generation(install, Generation::Current) {
        Ok(baseline) => BaselineChoice::Current(baseline),
        Err(current_error) => match inspect_generation(install, Generation::Previous) {
            Ok(baseline) => BaselineChoice::Previous(baseline),
            Err(previous_error) => BaselineChoice::NeedsHuman(format!(
                "no baseline generation can be trusted: current: {current_error}; previous: {previous_error}"
            )),
        },
    }
}

impl BaselineChoice {
    /// The pair to boot, when one exists.
    pub fn baseline(&self) -> Option<&Baseline> {
        match self {
            BaselineChoice::Current(baseline) | BaselineChoice::Previous(baseline) => {
                Some(baseline)
            }
            BaselineChoice::NeedsHuman(_) => None,
        }
    }
}

/// What [`ensure_baseline`] did before the installer registered the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaselineInstall {
    /// `baseline/current` was already a complete, hash-consistent pair; nothing was written.
    Kept,
    /// The pre-generation flat pair was copied into `baseline/current`.
    Migrated,
    /// `baseline/current` was seeded from the install's app binary and `--seed-sidecar`.
    Seeded,
    /// `baseline/current` was replaced by the installer's pair; the old generation is `previous`.
    Replaced,
}

/// Whether any of `pubkeys_hex` signed `sidecar`, reporting the last refusal when none did.
pub(crate) fn verify_any_signature(sidecar: &Sidecar, pubkeys_hex: &[&str]) -> Result<(), String> {
    let mut last = String::from("no key is embedded in this build");
    for key in pubkeys_hex {
        if *key == PLACEHOLDER_PUBKEY_HEX {
            continue;
        }
        match verify_seed_signature(sidecar, key) {
            Ok(()) => return Ok(()),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// The one place the first-generation signature is checked, named for the failure it prevents (C1).
fn verify_seed_signature(sidecar: &Sidecar, pubkey_hex: &str) -> Result<(), String> {
    let pubkey =
        parse_pubkey(pubkey_hex).map_err(|error| format!("refusing the seed baseline: {error}"))?;
    verify_signature(sidecar, &pubkey).map_err(|error| {
        // C1: one key owns the first generation. Naming the key (and the build-time variable that
        // carries it) is what turns "signature does not verify" from a key-regeneration session
        // into "you signed the seed with the release key".
        format!(
            "refusing the seed baseline: the seed sidecar must be signed with the launcher key \
             (SUMMRISE_LAUNCHER_PUBKEY), not the release key: {error}"
        )
    })
}

/// Make sure `baseline/current` is a complete pair **before** the service is registered.
///
/// The installer is the last moment a device can get a bootable generation from one process; the
/// supervisor cannot build one from nothing. Three cases, in order (NEW-1):
///
/// 1. `current` already verifies → leave it alone (`Kept`), including its signature, which the
///    supervisor does not re-check;
/// 2. the pre-generation flat pair `<install>/baseline/summrise-device.exe` +
///    `summrise-device.json` exists → migrate it into `current`, renaming the sidecar to
///    `baseline.json`; the sha256 gates the copy, so a flat pair whose bytes and sidecar disagree is
///    refused rather than promoted;
/// 3. otherwise seed from the app binary the installer downloaded plus the sidecar it shipped, passed
///    as `--seed-sidecar`: the sidecar's **signature** and the binary's sha256 must both verify with
///    the embedded launcher key.
///
/// No fourth case exists on purpose: if none of the three can produce a pair, the install fails with
/// a non-zero exit and nothing is registered, because a service that starts into `NeedsHuman` is an
/// install that lied about succeeding.
pub fn ensure_baseline(
    install: &Path,
    seed_sidecar: Option<&Path>,
    pubkey_hex: &str,
    replace: bool,
) -> Result<BaselineInstall, String> {
    // AN INSTALLER UPGRADE REPLACES THE GENERATION. The default keeps a proven current generation so
    // a re-run cannot clobber a rollback chain; `replace` is the installer saying "the tree I just
    // wrote is the version this machine should boot". The old generation rotates to `previous`, so
    // the swap's rollback still has somewhere to go.
    if replace {
        let Some(seed_sidecar) = seed_sidecar else {
            return Err(
                "--replace-baseline needs --seed-sidecar: the new generation must be signed"
                    .to_string(),
            );
        };
        let sidecar = load_sidecar(seed_sidecar)
            .map_err(|error| format!("cannot read the seed sidecar: {error}"))?;
        verify_seed_signature(&sidecar, pubkey_hex)?;
        let app = app_exe(install);
        if !app.is_file() {
            return Err(format!(
                "{} is missing; the installer must place the app before it replaces the baseline",
                app.display()
            ));
        }
        // A fresh install is a seed, not a replacement: saying "replaced" with nothing to rotate
        // would be the kind of log line that sends an operator looking for a previous generation
        // that never existed.
        let had_current = inspect_generation(install, Generation::Current).is_ok();
        if had_current {
            let previous = generation_dir(install, PREVIOUS_DIR);
            let _ = fs::remove_dir_all(&previous);
            let current = generation_dir(install, CURRENT_DIR);
            fs::rename(&current, &previous).map_err(|error| {
                format!(
                    "cannot rotate {} to {}: {error}",
                    current.display(),
                    previous.display()
                )
            })?;
        }
        install_generation_pair(install, &app, &sidecar)
            .map_err(|error| format!("cannot replace the baseline: {error}"))?;
        return Ok(if had_current {
            BaselineInstall::Replaced
        } else {
            BaselineInstall::Seeded
        });
    }

    if inspect_generation(install, Generation::Current).is_ok() {
        return Ok(BaselineInstall::Kept);
    }

    let legacy_exe = flat_exe(install);
    let legacy_sidecar = flat_sidecar(install);
    if legacy_exe.is_file() && legacy_sidecar.is_file() {
        let sidecar = load_sidecar(&legacy_sidecar)
            .map_err(|error| format!("cannot migrate the pre-generation baseline: {error}"))?;
        // A migration is a seed by another name: the same key must have signed it, or the first
        // generation would be whichever sidecar happened to sit beside the install.
        verify_seed_signature(&sidecar, pubkey_hex)
            .map_err(|error| format!("cannot migrate the pre-generation baseline: {error}"))?;
        install_generation_pair(install, &legacy_exe, &sidecar)
            .map_err(|error| format!("cannot migrate the pre-generation baseline: {error}"))?;
        return Ok(BaselineInstall::Migrated);
    }

    let Some(seed_sidecar) = seed_sidecar else {
        return Err(format!(
            "{} has no usable baseline generation and no pre-generation pair; the installer must \
             pass --seed-sidecar <path> so a fresh install can seed baseline/current",
            install.display()
        ));
    };
    let sidecar = load_sidecar(seed_sidecar)
        .map_err(|error| format!("cannot read the seed sidecar: {error}"))?;
    verify_seed_signature(&sidecar, pubkey_hex)?;
    let app = app_exe(install);
    if !app.is_file() {
        return Err(format!(
            "cannot seed the baseline: the app binary {} the sidecar describes is missing",
            app.display()
        ));
    }
    install_generation_pair(install, &app, &sidecar)
        .map_err(|error| format!("cannot seed the baseline: {error}"))?;
    Ok(BaselineInstall::Seeded)
}

/// Write `source_exe` and `sidecar` into `baseline/current`, proving the bytes before and after the
/// copy. The sidecar goes first and both files are synced and the directory flushed, so a kill can
/// only leave a pair whose hash disagrees — which `resolve_baseline` reports as unusable rather than
/// booting.
pub(crate) fn install_generation_pair(
    install: &Path,
    source_exe: &Path,
    sidecar: &Sidecar,
) -> Result<(), String> {
    install_generation_pair_in(install, source_exe, sidecar, CURRENT_DIR)
}

/// Write one complete generation pair under `dir_name` of the baseline directory, verifying both the
/// source and the copy against the sidecar's digest.
fn install_generation_pair_in(
    install: &Path,
    source_exe: &Path,
    sidecar: &Sidecar,
    dir_name: &str,
) -> Result<(), String> {
    match sha256_file(source_exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(hash) => {
            return Err(format!(
                "{} hashes to {hash}, not the sidecar's {}",
                source_exe.display(),
                sidecar.sha256
            ))
        }
        Err(error) => return Err(format!("cannot hash {}: {error}", source_exe.display())),
    }

    let current = generation_dir(install, dir_name);
    fs::create_dir_all(&current)
        .map_err(|error| format!("cannot create {}: {error}", current.display()))?;
    save_sidecar(&generation_sidecar(install, dir_name), sidecar)
        .map_err(|error| format!("cannot write the sidecar of {}: {error}", current.display()))?;
    let current_exe = generation_exe(install, dir_name);
    copy_file_synced(source_exe, &current_exe)
        .map_err(|error| format!("cannot write {}: {error}", current_exe.display()))?;
    match sha256_file(&current_exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(hash) => {
            return Err(format!(
                "the written current binary hashes to {hash}, not the sidecar's {}",
                sidecar.sha256
            ))
        }
        Err(error) => {
            return Err(format!(
                "cannot hash the written current binary {}: {error}",
                current_exe.display()
            ))
        }
    }
    sync_dir(&current).map_err(|error| format!("cannot flush {}: {error}", current.display()))?;
    Ok(())
}

/// Delete a leftover `pending` generation. Called at supervisor start, before anything reads the
/// baseline: a generation that was never proven by a probe must not be promoted by a restart.
pub fn discard_pending(install: &Path) -> io::Result<()> {
    let pending = generation_dir(install, PENDING_DIR);
    match fs::remove_dir_all(&pending) {
        Ok(()) => {
            if let Some(parent) = pending.parent() {
                sync_dir(parent)?;
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Write the staged pair into `baseline/pending` and prove the copy before the app is touched.
///
/// The sidecar goes first and both files are `sync_all`ed before their renames; the generation is
/// only a pair when both are present and agree. This is the adoption half of F2.
pub fn stage_pending(install: &Path, source_exe: &Path, sidecar: &Sidecar) -> Result<(), String> {
    let baseline = baseline_dir(install);
    fs::create_dir_all(&baseline)
        .map_err(|error| format!("cannot create {}: {error}", baseline.display()))?;
    let pending = generation_dir(install, PENDING_DIR);
    if pending.exists() {
        fs::remove_dir_all(&pending)
            .map_err(|error| format!("cannot clear {}: {error}", pending.display()))?;
    }
    fs::create_dir_all(&pending)
        .map_err(|error| format!("cannot create {}: {error}", pending.display()))?;

    save_sidecar(&generation_sidecar(install, PENDING_DIR), sidecar)
        .map_err(|error| format!("cannot write the pending sidecar: {error}"))?;
    let pending_exe = generation_exe(install, PENDING_DIR);
    copy_file_synced(source_exe, &pending_exe)
        .map_err(|error| format!("cannot stage {}: {error}", pending_exe.display()))?;

    match sha256_file(&pending_exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(hash) => {
            let _ = fs::remove_dir_all(&pending);
            return Err(format!(
                "the staged copy hashes to {hash}, not the signed {}",
                sidecar.sha256
            ));
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&pending);
            return Err(format!(
                "cannot hash the staged copy {}: {error}",
                pending_exe.display()
            ));
        }
    }
    sync_dir(&pending).map_err(|error| format!("cannot flush {}: {error}", pending.display()))?;
    sync_dir(&baseline).map_err(|error| format!("cannot flush {}: {error}", baseline.display()))?;
    Ok(())
}

/// Copy the proven `pending` binary over the app binary.
///
/// The caller has stopped the child. The pair is re-hashed first: staging happened before the stop,
/// so this is the time-of-check/time-of-use check for the swap itself.
pub fn install_pending_over_app(install: &Path, sidecar: &Sidecar) -> Result<(), String> {
    let pending_exe = generation_exe(install, PENDING_DIR);
    match sha256_file(&pending_exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => {}
        Ok(hash) => {
            return Err(format!(
                "the pending binary changed after it was staged ({hash} != {})",
                sidecar.sha256
            ))
        }
        Err(error) => {
            return Err(format!(
                "cannot hash the pending binary {}: {error}",
                pending_exe.display()
            ))
        }
    }
    let app = app_exe(install);
    copy_with_retry(&pending_exe, &app)
        .map_err(|error| format!("cannot install {}: {error}", app.display()))?;
    match sha256_file(&app) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => Ok(()),
        Ok(hash) => Err(format!(
            "the installed app hashes to {hash}, not the signed {}",
            sidecar.sha256
        )),
        Err(error) => Err(format!("cannot hash {}: {error}", app.display())),
    }
}

/// Commit a successfully probed `pending` generation: delete `previous`, rotate
/// `current` → `previous`, then `pending` → `current`.
///
/// The order is the transaction. A crash after the first rename leaves `previous` bootable and a
/// `pending` that the next start deletes; a crash before it leaves `current` untouched. If the
/// second rename fails, the first is reversed so the bootable pair stays in `current`.
pub fn commit_pending(install: &Path) -> Result<(), String> {
    let baseline = baseline_dir(install);
    let current = generation_dir(install, CURRENT_DIR);
    let previous = generation_dir(install, PREVIOUS_DIR);
    let pending = generation_dir(install, PENDING_DIR);

    if !pending.is_dir() {
        return Err(format!(
            "cannot commit: the pending generation {} is missing",
            pending.display()
        ));
    }
    if previous.exists() {
        fs::remove_dir_all(&previous)
            .map_err(|error| format!("cannot remove {}: {error}", previous.display()))?;
        sync_dir(&baseline)
            .map_err(|error| format!("cannot flush {}: {error}", baseline.display()))?;
    }
    if current.exists() {
        rename_with_retry(&current, &previous).map_err(|error| {
            format!(
                "cannot rotate {} to {}: {error}",
                current.display(),
                previous.display()
            )
        })?;
        sync_dir(&baseline)
            .map_err(|error| format!("cannot flush {}: {error}", baseline.display()))?;
    }
    if let Err(error) = rename_with_retry(&pending, &current) {
        if !current.exists() && previous.exists() {
            let _ = rename_with_retry(&previous, &current);
            let _ = sync_dir(&baseline);
        }
        return Err(format!(
            "cannot promote {} to {}: {error}",
            pending.display(),
            current.display()
        ));
    }
    sync_dir(&baseline).map_err(|error| format!("cannot flush {}: {error}", baseline.display()))?;
    sync_dir(&current).map_err(|error| format!("cannot flush {}: {error}", current.display()))?;
    Ok(())
}

/// Copy `previous` back over `current` as a whole pair.
///
/// This is the fallback repair and the rollback primitive: the two files move together, never one
/// of them, so a crash can only leave a pair whose hash disagrees (and thus resolves `previous`
/// again) or the copied pair.
pub fn restore_previous_into_current(install: &Path) -> Result<Baseline, String> {
    let previous = match inspect_generation(install, Generation::Previous) {
        Ok(previous) => previous,
        Err(error) => return Err(format!("cannot restore from previous: {error}")),
    };
    let current = generation_dir(install, CURRENT_DIR);
    fs::create_dir_all(&current)
        .map_err(|error| format!("cannot create {}: {error}", current.display()))?;
    save_sidecar(&generation_sidecar(install, CURRENT_DIR), &previous.sidecar)
        .map_err(|error| format!("cannot write the current sidecar: {error}"))?;
    copy_file_synced(&previous.exe, &generation_exe(install, CURRENT_DIR))
        .map_err(|error| format!("cannot write the current binary: {error}"))?;
    sync_dir(&current).map_err(|error| format!("cannot flush {}: {error}", current.display()))?;
    inspect_generation(install, Generation::Current)
        .map_err(|error| format!("the restored current generation is inconsistent: {error}"))
}

/// Resolve and install the verified app bytes, repairing from the latest trusted generation.
///
/// Returns the baseline the app now matches. Used by a rollback after a failed probe and by the
/// supervisor's start when `current` itself is unusable. It writes **no** `repair.log` record: a swap
/// rollback's outcome is the swap result, and the startup caller decides separately whether a repair
/// happened (see [`verify_or_restore_at_startup`]).
pub fn restore_current_app(install: &Path) -> Result<Baseline, String> {
    let baseline = match resolve_baseline(install) {
        BaselineChoice::Current(baseline) => baseline,
        BaselineChoice::Previous(_) => restore_previous_into_current(install)?,
        BaselineChoice::NeedsHuman(reason) => return Err(reason),
    };
    match verify_or_restore(install, &baseline) {
        Restore::Ok | Restore::Restored => Ok(baseline),
        Restore::NeedsHuman(reason) => Err(reason),
    }
}

/// Boot the retired generation and record it: the startup half of "current was unusable".
///
/// Returns the generation that was booted after rebuilding `current` from it. The record is written
/// **before** the caller starts the child, so a device that comes back from the previous generation
/// always leaves the evidence behind; a record that cannot be written is loud but does not turn a
/// repaired device into a broken one.
pub fn restore_from_previous_at_startup(install: &Path) -> Result<Baseline, String> {
    let baseline = restore_current_app(install)?;
    if let Err(error) = append_repair_record(install, "previous", &baseline.sidecar.sha256) {
        eprintln!(
            "launch: warning: restored the app from the previous generation but cannot append {}: {error}",
            repair_log(install).display()
        );
    }
    Ok(baseline)
}

/// Verify the app against a baseline generation; restore it from that generation when it is missing,
/// empty or corrupt. Never returns before the app either matches the expected hash or a human is
/// named.
///
/// This function is deliberately silent: it is also the rollback's restore path, and a rollback
/// during a swap is **not** a self-repair — its outcome is the swap result ("rolled back from X"),
/// which the app records. Writing `repair.log` here would let the repair verdict overwrite that more
/// specific outcome on the next start (round 2). Only [`verify_or_restore_at_startup`] records.
pub fn verify_or_restore(install: &Path, baseline: &Baseline) -> Restore {
    let app = app_exe(install);
    let defect = match app_defect(&app, &baseline.sidecar.sha256) {
        None => return Restore::Ok,
        Some(defect) => defect,
    };

    if !baseline.exe.is_file() {
        return Restore::NeedsHuman(format!(
            "the {} baseline binary is missing ({}) and the app is {defect}",
            baseline.generation.label(),
            baseline.exe.display()
        ));
    }
    match sha256_file(&baseline.exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&baseline.sidecar.sha256) => {}
        Ok(hash) => {
            return Restore::NeedsHuman(format!(
                "the {} baseline hash {hash} does not match the sidecar {} (app: {defect})",
                baseline.generation.label(),
                baseline.sidecar.sha256
            ))
        }
        Err(error) => {
            return Restore::NeedsHuman(format!(
                "the {} baseline {} cannot be read: {error}",
                baseline.generation.label(),
                baseline.exe.display()
            ))
        }
    }

    let mut last = String::from("no attempt was made");
    for attempt in 1..=RESTORE_ATTEMPTS {
        match copy_file_synced(&baseline.exe, &app) {
            Ok(()) => match sha256_file(&app) {
                Ok(hash) if hash.eq_ignore_ascii_case(&baseline.sidecar.sha256) => {
                    return Restore::Restored;
                }
                Ok(hash) => last = format!("attempt {attempt}: copied hash {hash} did not match"),
                Err(error) => last = format!("attempt {attempt}: re-hash failed: {error}"),
            },
            Err(error) => last = format!("attempt {attempt}: copy failed: {error}"),
        }
    }
    Restore::NeedsHuman(format!(
        "could not restore {} from {} after {RESTORE_ATTEMPTS} attempts ({last})",
        app.display(),
        baseline.exe.display()
    ))
}

/// The **startup** half of the repair path: verify or restore, and record a real self-repair.
///
/// This is the only caller that writes `repair.log`. A swap rollback restores through
/// [`verify_or_restore`] directly (via [`restore_current_app`]) and must not write a repair record:
/// it already has a more specific outcome in `swap.result.json`, and the app ingests both at the next
/// start. A log that cannot be written must not turn a repaired device into a broken one, but it is
/// loud because the record is the point.
pub fn verify_or_restore_at_startup(install: &Path, baseline: &Baseline) -> Restore {
    match verify_or_restore(install, baseline) {
        Restore::Restored => {
            if let Err(error) = append_repair_log(install, &baseline.sidecar.sha256) {
                eprintln!(
                    "launch: warning: restored the app but cannot append {}: {error}",
                    repair_log(install).display()
                );
            }
            Restore::Restored
        }
        other => other,
    }
}

/// Append one repair record to `<install>/repair.log`.
///
/// The line is exactly `{"ts_ms":…,"kind":"repaired","from":"baseline","sha256":…}` — the shape the
/// app's reader consumes. `sync_all` makes the evidence durable before the app starts and quotes it:
/// a record that dies in the page cache is a record the canary cannot show.
pub fn append_repair_log(install: &Path, sha256: &str) -> io::Result<()> {
    append_repair_record(install, "baseline", sha256)
}

/// Append one repair record that names **which generation** the bytes came from.
///
/// `baseline` is the normal repair: the app copy no longer matched the verified current generation
/// and was rewritten from it. `previous` is the boot-time substitution: `current` itself was
/// unusable, so the supervisor booted the retired generation and rebuilt `current` from it. Before
/// this existed the second case was silent — the device came back, and nothing on disk said why or
/// from which build (`2026-10-22`: a deleted `current\summrise-device.exe` was repaired to the
/// previous generation and left no record at all).
pub fn append_repair_record(install: &Path, from: &'static str, sha256: &str) -> io::Result<()> {
    #[derive(Serialize)]
    struct RepairRecord<'a> {
        ts_ms: u64,
        kind: &'static str,
        from: &'static str,
        sha256: &'a str,
    }

    let record = RepairRecord {
        ts_ms: now_ms(),
        kind: "repaired",
        from,
        sha256,
    };
    let mut line = serde_json::to_string(&record).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot serialize the repair record: {error}"),
        )
    })?;
    line.push('\n');
    let path = repair_log(install);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.write_all(line.as_bytes())?;
    file.sync_all()
}

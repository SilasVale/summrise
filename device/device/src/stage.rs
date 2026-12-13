//! The hidden `--stage` mode: parse its command line, verify and stage the artifact, guard the
//! rollback memory and audit an override.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use summrise_core::manifest::Manifest;
use summrise_core::RolledBackArtifact;

use crate::config;
use crate::store::{self, Store};
use crate::update::{self, KeyError, StagedRelease, SwapResult};
use crate::updater;

use super::{install_staged, is_sha256_hex};

/// Why the hidden staging mode could not run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StageModeError {
    /// The command line is not `<artifact> <manifest.json> [--install <install>]
    /// [--data <data>] [--force-reinstall <sha256>]`.
    Usage,
    /// A path could not be read, the manifest could not be parsed, or the release was refused.
    Failed(String),
    /// The artifact's digest is in the device's rollback memory and the operator did not name it
    /// with `--force-reinstall`. This is a policy answer, so the mode exits 4 like `--check-update`.
    Refused(String),
}

/// One parsed `--stage` command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StageInvocation {
    /// The downloaded bytes to verify and stage.
    pub(super) artifact: PathBuf,
    /// The signed manifest that says what the artifact is.
    pub(super) manifest: PathBuf,
    /// The install root whose layout decides the staged destination (fix design F3).
    pub(super) install: PathBuf,
    /// The data directory holding `state.json` and its rollback memory, when the operator named it.
    pub(super) data: Option<PathBuf>,
    /// The one digest the operator explicitly allows again, as 64 lower-hex characters.
    pub(super) force_reinstall: Option<String>,
}

/// The hidden `--stage <artifact> <manifest.json> [--install <install>] [--data <data>]
/// [--force-reinstall <sha256>]` mode.
///
/// This is not a second update path: the artifact is verified, written to the destination the
/// install's layout names — the flat staged pair, or `<install>/versions/<version>/` when
/// `current.txt` makes it versioned — and then handed to the launcher. The install is not an output
/// path — every destination is derived from it — so a caller cannot make the app overwrite the app
/// binary or a baseline sidecar (fix design F3). The key is the same compile-time seam the service
/// uses, so the lifecycle test exercises the real verifier rather than a test-only one.
///
/// **The rollback guard needs `--data`.** `state.json` is the only place the device remembers an
/// artifact it rolled back; when `--data` names the directory that holds it, this mode refuses a
/// digest in that list (exit 4) unless `--force-reinstall <sha256>` names exactly that digest, and
/// audits the override before staging. Without `--data` the mode cannot see the memory and stages the
/// artifact — the guard is opt-in by naming the state document, and the caller that omits it is
/// saying it does not have one.
///
/// **This mode never writes the state document.** The serving app is its only writer; on a
/// pre-versioned install the durable facts are the staged pair and `<install>/swap.request.json`,
/// which the app folds into `update.phase = staged` at its next start or poll. On a versioned install
/// the launcher's `--apply` owns the pointer write and the restart.
pub(super) fn stage_from_args(args: &[OsString]) -> Result<SwapResult, StageModeError> {
    stage_from_args_with_key(args, update::release_pubkey())
}

/// The testable half of [`stage_from_args`]: the key is a parameter so a test can drive the whole
/// mode with the fixed fixture key, exactly as `--check-update`'s key seam does.
pub(super) fn stage_from_args_with_key(
    args: &[OsString],
    pubkey: Result<VerifyingKey, KeyError>,
) -> Result<SwapResult, StageModeError> {
    let invocation = parse_stage_args(args)?;
    let staged = stage_with_key(&invocation, pubkey)?;
    install_staged(&invocation.install, &staged, invocation.data.as_deref())
        .map_err(StageModeError::Failed)
}

/// Parse the stage command line.
///
/// `<install>` comes from `--install`, then `SUMMRISE_INSTALL`, then the install root this binary
/// belongs to: a flat install's own directory, or — under `versions/<name>/` — the directory that
/// holds `current.txt` (`updater::install_root` makes that decision for both hidden modes). There is
/// deliberately no argument that names either output file. `--data` is the rollback guard's input and
/// the handoff's launcher data directory.
pub(super) fn parse_stage_args(args: &[OsString]) -> Result<StageInvocation, StageModeError> {
    let mut artifact = None;
    let mut manifest = None;
    let mut install = None;
    let mut data = None;
    let mut force_reinstall = None;

    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--install") => {
                let value = arguments.next().ok_or(StageModeError::Usage)?;
                install = Some(PathBuf::from(value));
            }
            Some("--data") => {
                // The guard's input, not an ignored compatibility flag: the state document is where
                // the rolled-back digest lives (review I3).
                let value = arguments.next().ok_or(StageModeError::Usage)?;
                data = Some(PathBuf::from(value));
            }
            Some("--force-reinstall") => {
                let value = arguments.next().ok_or(StageModeError::Usage)?;
                let text = value.to_str().ok_or(StageModeError::Usage)?;
                if !is_sha256_hex(text) {
                    return Err(StageModeError::Usage);
                }
                force_reinstall = Some(text.to_ascii_lowercase());
            }
            Some(flag) if flag.starts_with("--") => return Err(StageModeError::Usage),
            _ => {
                if artifact.is_none() {
                    artifact = Some(PathBuf::from(argument));
                } else if manifest.is_none() {
                    manifest = Some(PathBuf::from(argument));
                } else {
                    return Err(StageModeError::Usage);
                }
            }
        }
    }

    let (Some(artifact), Some(manifest)) = (artifact, manifest) else {
        return Err(StageModeError::Usage);
    };
    let install = install
        .or_else(|| std::env::var_os("SUMMRISE_INSTALL").map(PathBuf::from))
        .or_else(|| updater::install_root().ok())
        .ok_or(StageModeError::Usage)?;

    Ok(StageInvocation {
        artifact,
        manifest,
        install,
        data,
        force_reinstall,
    })
}

/// The testable half of [`stage_from_args`]: the key is a parameter so a test can supply the fixed
/// fixture key without rebuilding the binary with `SUMMRISE_RELEASE_PUBKEY`.
pub(super) fn stage_with_key(
    invocation: &StageInvocation,
    pubkey: Result<VerifyingKey, KeyError>,
) -> Result<StagedRelease, StageModeError> {
    // Fail closed before reading a file an untrusted manifest could have named: a placeholder build
    // cannot stage anything, and its refusal should say that rather than report a parse error.
    let pubkey =
        pubkey.map_err(|error| StageModeError::Failed(format!("refusing the update: {error}")))?;

    let bytes = fs::read(&invocation.artifact).map_err(|error| {
        StageModeError::Failed(format!(
            "cannot read {}: {error}",
            invocation.artifact.display()
        ))
    })?;
    let document = fs::read(&invocation.manifest).map_err(|error| {
        StageModeError::Failed(format!(
            "cannot read {}: {error}",
            invocation.manifest.display()
        ))
    })?;
    let manifest: Manifest = serde_json::from_slice(&document).map_err(|error| {
        StageModeError::Failed(format!(
            "cannot parse {}: {error}",
            invocation.manifest.display()
        ))
    })?;

    // The digest guard sits before the stager so a remembered artifact is refused without being
    // written to the layout's destination. The bytes and the signed manifest must agree first: a
    // manifest naming a different digest is the stager's `Sha` refusal, not evidence about this
    // artifact.
    let digest = summrise_release::sha256_hex(&bytes);
    let mut forced_override = None;
    if digest.eq_ignore_ascii_case(&manifest.sha256) {
        if let Some(data) = &invocation.data {
            let rolled_back = read_rolled_back(data, &invocation.install)?;
            if let Some(artifact) = rolled_back
                .iter()
                .find(|artifact| artifact.sha256.eq_ignore_ascii_case(&digest))
            {
                let forced = invocation
                    .force_reinstall
                    .as_deref()
                    .is_some_and(|sha256| sha256.eq_ignore_ascii_case(&digest));
                if !forced {
                    return Err(StageModeError::Refused(format!(
                        "this device rolled back the artifact {digest} (version {}, at {} ms); \
                         pass --force-reinstall {digest} to install it anyway",
                        artifact.version, artifact.at_ms
                    )));
                }
                forced_override = Some((data.clone(), artifact.at_ms));
            }
        }
    }

    let staged = update::stage(&bytes, &manifest, &pubkey, &invocation.install)
        .map_err(|error| StageModeError::Failed(format!("refusing the update: {error}")))?;

    // The override is audited only after the release verified: an audit line is evidence that a
    // checked artifact was allowed again, not a record of a malformed one. The stage is already on
    // disk, but no swap request has been written, so an audit failure stops the update.
    if let Some((data, rolled_back_at_ms)) = forced_override {
        store::record_force_reinstall(&data, &manifest.version, &digest, rolled_back_at_ms)
            .map_err(|error| {
                StageModeError::Failed(format!(
                    "cannot audit the force-reinstall override: {error}"
                ))
            })?;
    }
    Ok(staged)
}

/// Read the rollback memory from `<data>/state.json`.
///
/// A `--stage` run that names `--data` has asked for the guard, so a state document it cannot read is
/// a refusal rather than an empty list: staging without the memory is exactly what the guard exists
/// to stop.
fn read_rolled_back(
    data: &Path,
    install: &Path,
) -> Result<Vec<RolledBackArtifact>, StageModeError> {
    let state_path = Store::new(install, data, config::Release::standalone()).state_path();
    let bytes = fs::read(&state_path).map_err(|error| {
        StageModeError::Failed(format!(
            "cannot read the rollback memory from {}: {error}; the rolled-back guard needs \
             --data to name the state document",
            state_path.display()
        ))
    })?;
    let document = String::from_utf8(bytes).map_err(|_| {
        StageModeError::Failed(format!(
            "the state document {} is not valid UTF-8",
            state_path.display()
        ))
    })?;
    let state = summrise_core::State::parse(&document).map_err(|error| {
        StageModeError::Failed(format!(
            "cannot read the rollback memory from {}: {error}",
            state_path.display()
        ))
    })?;
    Ok(state.rolled_back)
}

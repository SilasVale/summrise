//! The hidden `--check-update` mode: parse its command line, read the installed release and the
//! rollback memory, fetch and verify a release document, stage it and hand it to the launcher.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use summrise_core::RolledBackArtifact;

use crate::config;
use crate::store::{self, Store};
use crate::update::{self, KeyError, SwapResult};
use crate::updater;

use super::{install_staged, is_sha256_hex, report_swap};

/// What one `--check-update` run produced.
///
/// "Already current" is a lane outcome, not an error: it exits 0 and prints a machine-readable
/// `up_to_date <version>`. A second run of the same check is therefore a safe, successful no-op
/// rather than a refusal the operator has to explain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CheckUpdateOutcome {
    /// The verified document names the release this device already runs.
    UpToDate {
        /// The installed version the document named.
        version: String,
    },
    /// The supervisor answered a swap request.
    Swap(SwapResult),
}

/// The line an already-current device prints. A script distinguishes it from `applied`.
pub(super) fn up_to_date_line(version: &str) -> String {
    format!("up_to_date {version}")
}

/// Print a completed check: the `up_to_date` line, or the supervisor's answer unchanged.
pub(super) fn report_check_update(outcome: &CheckUpdateOutcome) {
    match outcome {
        CheckUpdateOutcome::UpToDate { version } => println!("{}", up_to_date_line(version)),
        CheckUpdateOutcome::Swap(result) => report_swap(result),
    }
}

/// Why the hidden `--check-update` mode could not run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CheckUpdateModeError {
    /// The command line is not `<url> [--channel stable|canary] [--install <install>]`, or the URL
    /// is not an absolute https (or loopback http) URL. A bad command line exits 2, like `--stage`'s
    /// usage errors.
    Usage,
    /// There is no state document to read: no `--data`/`SUMMRISE_DATA` was named, or the file it
    /// names is absent. The rollback memory lives only there, so the baseline sidecar cannot stand in
    /// for it. The message names `--data`, and the mode exits 2. (A document that exists but cannot
    /// be inspected or parsed is [`CheckUpdateModeError::Failed`], exit 1 — it is a broken device,
    /// not a missing argument.)
    MissingData,
    /// The document verified but this device must not install it: the channel is not one it follows,
    /// or the release is older than the installed version, or its own `min_version` is above its
    /// version. This is a policy answer, not a failed attempt — nothing was staged and nothing will
    /// be retried, so it exits 4 like the supervisor's own `refused` and stays distinguishable from
    /// a broken update (exit 1) in a script. An **equal** version is not this variant: it is
    /// [`CheckUpdateOutcome::UpToDate`] and exits 0.
    Refused(String),
    /// The document could not be fetched or verified, the artifact could not be downloaded, the
    /// release could not be staged, or the supervisor did not answer.
    Failed(String),
}

/// One parsed `--check-update` command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CheckUpdateInvocation {
    /// The release document to fetch.
    pub(super) url: String,
    /// Accept a plaintext release host on a tunnel the operator names.
    pub(super) allow_plaintext: bool,
    /// An explicit revocations list URL. `None` reads the artifact's sibling `revocations.json`.
    pub(super) revocations: Option<String>,
    /// The channel this device follows; `stable` unless the operator says otherwise.
    pub(super) channel: summrise_release::Channel,
    /// The install root to stage under; `None` means the running app's own directory.
    pub(super) install: Option<PathBuf>,
    /// The data directory holding `state.json`, when the serving app's `--data` was given. `None`
    /// means `SUMMRISE_DATA`; it never means `<install>/data`, which is not the launcher's data
    /// directory.
    pub(super) data: Option<PathBuf>,
    /// The exact digest an operator has explicitly allowed to be installed again.
    ///
    /// This overrides only the artifact-level refusal (a digest that rolled back here), never the
    /// channel or version policy; the digest is checked against the document, not trusted blindly.
    pub(super) force_reinstall: Option<String>,
}

/// Parse the `--check-update <url> [--channel stable|canary] [--install <install>]
/// [--data <data>] [--force-reinstall <sha256>]` line.
///
/// The URL is parsed here, before any request is made, so a malformed address or a plain-http
/// non-loopback address is a usage error (exit 2) rather than a transport failure after a document
/// was already trusted. `--data` is the serving app's flag, repeated here because the version policy
/// needs the release this device is actually running and the rollback memory only the state document
/// carries. `--force-reinstall` is a digest, validated as one here so a typo is a usage error rather
/// than an override that silently matches nothing.
pub(super) fn parse_check_update_args(
    args: &[OsString],
) -> Result<CheckUpdateInvocation, CheckUpdateModeError> {
    let mut url = None;
    let mut revocations = None;
    let mut channel = summrise_release::Channel::Stable;
    let mut install = None;
    let mut data = None;
    let mut force_reinstall = None;

    let mut allow_plaintext = false;
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--channel") => {
                let value = arguments.next().ok_or(CheckUpdateModeError::Usage)?;
                let text = value.to_str().ok_or(CheckUpdateModeError::Usage)?;
                channel = text
                    .parse::<summrise_release::Channel>()
                    .map_err(|_| CheckUpdateModeError::Usage)?;
            }
            Some("--revocations") => {
                let value = arguments.next().ok_or(CheckUpdateModeError::Usage)?;
                let text = value.to_str().ok_or(CheckUpdateModeError::Usage)?;
                revocations = Some(text.to_owned());
            }
            Some("--allow-plaintext") => allow_plaintext = true,
            Some("--install") => {
                let value = arguments.next().ok_or(CheckUpdateModeError::Usage)?;
                install = Some(PathBuf::from(value));
            }
            Some("--data") => {
                let value = arguments.next().ok_or(CheckUpdateModeError::Usage)?;
                data = Some(PathBuf::from(value));
            }
            Some("--force-reinstall") => {
                let value = arguments.next().ok_or(CheckUpdateModeError::Usage)?;
                let text = value.to_str().ok_or(CheckUpdateModeError::Usage)?;
                if !is_sha256_hex(text) {
                    return Err(CheckUpdateModeError::Usage);
                }
                force_reinstall = Some(text.to_ascii_lowercase());
            }
            Some(flag) if flag.starts_with("--") => return Err(CheckUpdateModeError::Usage),
            _ => {
                if url.is_some() {
                    return Err(CheckUpdateModeError::Usage);
                }
                url = Some(
                    argument
                        .to_str()
                        .ok_or(CheckUpdateModeError::Usage)?
                        .to_owned(),
                );
            }
        }
    }

    let url = url.ok_or(CheckUpdateModeError::Usage)?;
    // Validate both URLs after the whole command line is read, so `--allow-plaintext` may appear
    // before or after the URL it applies to.
    updater::http_url(&url, allow_plaintext).map_err(|_| CheckUpdateModeError::Usage)?;
    if let Some(revocations) = &revocations {
        updater::http_url(revocations, allow_plaintext).map_err(|_| CheckUpdateModeError::Usage)?;
    }
    Ok(CheckUpdateInvocation {
        url,
        allow_plaintext,
        revocations,
        channel,
        install,
        data,
        force_reinstall,
    })
}

/// The launcher's signed sidecar under `<install>/baseline/current/`.
pub(super) const BASELINE_SIDECAR: &str = "baseline.json";

/// The data directory named on the command line, if one was named.
///
/// `--data`, then `SUMMRISE_DATA`: both are the serving app's contract, and neither is guessed from
/// `<install>`. A state document found at a guessed path can name a different release than the one
/// the launcher is actually serving, which is exactly how a downgrade slips past the version policy.
fn explicit_data_dir(invocation: &CheckUpdateInvocation) -> Option<PathBuf> {
    invocation
        .data
        .clone()
        .or_else(|| std::env::var_os("SUMMRISE_DATA").map(PathBuf::from))
}

/// The local facts the update decision needs: the release this device runs and the artifacts it
/// remembers failing here.
pub(super) struct InstalledRelease {
    /// The running release's version, which the version policy compares against.
    pub(super) version: String,
    /// Artifacts the supervisor rolled back on this device, newest last.
    pub(super) rolled_back: Vec<RolledBackArtifact>,
}

/// Read the installed release and the rollback memory from a state document.
///
/// [`Store::load`] treats a missing file as an initial document, whose version is this binary's
/// crate version. That convenience is wrong here: the installed version must come from the file or
/// not at all. The caller has already checked the path with `fs::metadata`; this read is the one that
/// must succeed. The read is all this mode does with the document: `--check-update` never writes it.
fn state_facts(path: &Path) -> Result<InstalledRelease, CheckUpdateModeError> {
    let bytes = fs::read(path).map_err(|error| {
        CheckUpdateModeError::Failed(format!(
            "cannot read the installed version from {}: {error}",
            path.display()
        ))
    })?;
    let document = String::from_utf8(bytes).map_err(|_| {
        CheckUpdateModeError::Failed(format!(
            "the state document {} is not valid UTF-8",
            path.display()
        ))
    })?;
    let state = summrise_core::State::parse(&document).map_err(|error| {
        CheckUpdateModeError::Failed(format!(
            "cannot read the installed version from {}: {error}",
            path.display()
        ))
    })?;
    Ok(InstalledRelease {
        version: state.install.version,
        rolled_back: state.rolled_back,
    })
}

/// The release this device is running and what it remembers failing, which the update decision
/// needs.
///
/// **The state document is required.** The rollback memory lives only in `state.json`: the launcher's
/// signed `<install>/baseline/current/baseline.json` carries a version but no history, and an explicit
/// version carries neither. Falling back to either would silently hand the digest guard an empty
/// list, which is the bypass review I3 found. A missing or unreadable state document is therefore a
/// refusal (exit 2) naming `--data`; it is never an empty memory.
///
/// The build's own `CARGO_PKG_VERSION` is never a fallback either: it is the version the signer was
/// compiled at, not the version the device runs. Existence is decided with `fs::metadata`, not
/// `Path::exists`: a permission error is a failure to report, not an absent document.
pub(super) fn installed_release(
    invocation: &CheckUpdateInvocation,
    install: &Path,
) -> Result<InstalledRelease, CheckUpdateModeError> {
    let Some(data) = explicit_data_dir(invocation) else {
        return Err(CheckUpdateModeError::MissingData);
    };
    let state_path = Store::new(install, data, config::Release::standalone()).state_path();
    match fs::metadata(&state_path) {
        Ok(_) => state_facts(&state_path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(CheckUpdateModeError::MissingData)
        }
        Err(error) => Err(CheckUpdateModeError::Failed(format!(
            "cannot inspect the state document {}: {error}",
            state_path.display()
        ))),
    }
}

/// The hidden `--check-update` mode: fetch, verify, stage, then hand the release to the launcher.
///
/// `--install` names the install root the layout derives its destination from (and whose
/// `swap.request.json` the supervisor polls on a pre-versioned install); without it, the root is
/// derived from this executable (`updater::install_root`).
pub(super) async fn check_update_from_args(
    args: &[OsString],
) -> Result<CheckUpdateOutcome, CheckUpdateModeError> {
    // Only the production CLI entry delivers the managed browser pack. The testable half below
    // leaves it off, so a mock CLI test can never reach the real 129 MB pack host.
    check_update_from_args_with_opts(args, update::release_pubkey(), true).await
}

/// The testable half of [`check_update_from_args`]: the release key is an argument, so a test can
/// drive the whole mode with the fixture key the stager's tests use. Pack delivery defaults off
/// here — mock CLI tests must not download the pinned pack from the real host; production turns it
/// on explicitly through [`check_update_from_args`].
#[cfg(test)]
pub(super) async fn check_update_from_args_with_key(
    args: &[OsString],
    pubkey: Result<VerifyingKey, KeyError>,
) -> Result<CheckUpdateOutcome, CheckUpdateModeError> {
    check_update_from_args_with_opts(args, pubkey, false).await
}

/// The single implementation of the check-update mode. `deliver_browser_pack` comes from the
/// caller: the production entry sets it, the testable entry leaves it off.
async fn check_update_from_args_with_opts(
    args: &[OsString],
    pubkey: Result<VerifyingKey, KeyError>,
    deliver_browser_pack: bool,
) -> Result<CheckUpdateOutcome, CheckUpdateModeError> {
    let invocation = parse_check_update_args(args)?;
    let install = match &invocation.install {
        Some(install) => install.clone(),
        None => updater::install_root().map_err(|error| {
            CheckUpdateModeError::Failed(format!("cannot find the install directory: {error}"))
        })?,
    };
    let installed = installed_release(&invocation, &install)?;
    let pubkey = pubkey
        .map_err(|error| CheckUpdateModeError::Failed(format!("refusing the update: {error}")))?;
    let cfg = updater::UpdateConfig {
        allow_plaintext: invocation.allow_plaintext,
        deliver_browser_pack,
        ..updater::UpdateConfig::default()
    };
    let policy = updater::ReinstallPolicy {
        rolled_back: &installed.rolled_back,
        force_reinstall: invocation.force_reinstall.as_deref(),
    };

    let checked = if invocation.install.is_some() {
        updater::check_update_with(
            &invocation.url,
            invocation.revocations.as_deref(),
            invocation.channel,
            &installed.version,
            &install,
            &cfg,
            policy,
            &pubkey,
        )
        .await
    } else {
        updater::check_update(
            &invocation.url,
            invocation.revocations.as_deref(),
            invocation.channel,
            &installed.version,
            &cfg,
            policy,
        )
        .await
    };
    let staged = match checked {
        // The document verified and names the installed version. Nothing is staged and no swap is
        // requested: the state document, the baseline and the running process all stay as they are.
        Ok(updater::CheckOutcome::UpToDate) => {
            return Ok(CheckUpdateOutcome::UpToDate {
                version: installed.version,
            });
        }
        Ok(updater::CheckOutcome::Staged(staged)) => staged,
        // `select` refused the document: the signature is genuine, but this device is not the
        // release's audience. That answer needs no retry and no investigation — it is the lane's
        // fourth outcome, not a failure to fetch.
        Err(updater::UpdateError::Refused(reason)) => {
            return Err(CheckUpdateModeError::Refused(format!(
                "this device refuses the release: {reason}"
            )));
        }
        // The artifact-level refusal is the same kind of policy answer: this exact build failed
        // here. The error's Display names the version, the digest and when it failed.
        Err(error @ updater::UpdateError::RolledBack { .. })
        | Err(error @ updater::UpdateError::Revoked { .. }) => {
            return Err(CheckUpdateModeError::Refused(format!(
                "this device refuses the release: {error}"
            )));
        }
        Err(other) => {
            return Err(CheckUpdateModeError::Failed(format!(
                "the update was not staged: {other}"
            )));
        }
    };

    // An override is an operator action, so it is audited before the supervisor is asked to swap.
    // The updater has already checked that this is the exact digest the operator named; here the
    // record names the artifact that failed and when, so the audit explains why an exception was
    // made. An audit that cannot be written stops the update rather than leaving an unrecorded one.
    if let Some(forced) = &invocation.force_reinstall {
        if forced.eq_ignore_ascii_case(&staged.sha256) {
            if let Some(artifact) = installed
                .rolled_back
                .iter()
                .find(|artifact| artifact.sha256.eq_ignore_ascii_case(&staged.sha256))
            {
                let data = explicit_data_dir(&invocation).ok_or_else(|| {
                    CheckUpdateModeError::Failed(
                        "cannot audit the force-reinstall override: no data directory".to_owned(),
                    )
                })?;
                store::record_force_reinstall(
                    &data,
                    &staged.version,
                    &staged.sha256,
                    artifact.at_ms,
                )
                .map_err(|error| {
                    CheckUpdateModeError::Failed(format!(
                        "cannot audit the force-reinstall override: {error}"
                    ))
                })?;
            }
        }
    }

    // The stage is not recorded here: the serving app is the state document's only writer, and this
    // mode may run while it serves. A legacy install leaves `swap.request.json` for the supervisor
    // and folds its answer in later; a versioned install leaves the outcome to the launcher, which
    // moves the pointer and (with `--apply`) restarts the service. A refusal is visible in the state
    // the console reads, without this process ever opening the document for writing.
    let data = explicit_data_dir(&invocation);
    let swap =
        install_staged(&install, &staged, data.as_deref()).map_err(CheckUpdateModeError::Failed)?;
    Ok(CheckUpdateOutcome::Swap(swap))
}

/// The `--check-update` exit contract: 0 applied **or already current**, 3 rolled back, 4 refused,
/// 1 error, 2 usage.
///
/// The supervisor's verdict is the same `SwapOutcome::exit_code` `--stage` returns. An up-to-date
/// document is a success with nothing to do, so it shares 0 with `applied` and is distinguished by
/// its `up_to_date <version>` line. A refused *document* exits 4: the release is not for this
/// device (wrong channel, older than installed, or malformed policy), which is the same answer as a
/// refused swap, while 1 is reserved for an attempt that could be retried or investigated.
pub(super) fn check_update_exit_code(
    result: &Result<CheckUpdateOutcome, CheckUpdateModeError>,
) -> u8 {
    match result {
        Ok(CheckUpdateOutcome::UpToDate { .. }) => 0,
        Ok(CheckUpdateOutcome::Swap(result)) => result.outcome.exit_code(),
        Err(CheckUpdateModeError::Usage) => 2,
        Err(CheckUpdateModeError::MissingData) => 2,
        Err(CheckUpdateModeError::Refused(_)) => 4,
        Err(CheckUpdateModeError::Failed(_)) => 1,
    }
}

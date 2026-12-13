//! The swap executor: one request, one transaction, one answer.
//!
//! Extracted from `win.rs` (eleventh split cut): the app asks for a swap through a request file;
//! [`poll_swap`] validates it against the staged pair, [`run_swap`] stops the child, installs the
//! pair, proves the candidate and commits the baseline, and [`roll_back`] puts the pointer back
//! when any step fails. This module owns the transaction; every decision is a call into the pure
//! half in `summrise_launch`.

use super::*;

/// What one poll of the request file did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwapPoll {
    /// No request file.
    None,
    /// A request was consumed (applied, rolled back or refused), but the child did not change.
    Handled,
    /// A transaction ran and installed a different child.
    Swapped,
    /// The service is stopping; the update was abandoned before it was committed.
    Stopped,
}

/// The result of the shared transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SwapAct {
    /// The new build passed both probes and is the committed `current` generation.
    Applied,
    /// The new build failed and a trusted generation is serving again.
    RolledBack { reason: String },
}

/// A refusal before the app was touched, or a failure after the stop.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SwapError {
    /// Nothing was stopped; the request can be retried.
    Refused(String),
    /// The app was stopped and could not be recovered cleanly.
    Failed(String),
    /// The service was asked to stop; the transaction was abandoned at a safe point and the next
    /// start repairs from the committed baseline.
    Stopped(String),
}

/// Who owns the process during a legacy (pre-versioned) transaction.
///
/// The supervisor owns one child; the transaction stops it, replaces the flat app and starts the
/// replacement. The versioned layout does not use this path: `--apply` and `--install-version` move
/// a pointer instead of overwriting a running file.
trait SwapOwner {
    /// Stop the process that was serving before the transaction.
    fn stop_current(&mut self) -> Result<(), String>;
    /// Kill the child this transaction started (the failed candidate, or a restored one before a
    /// service replaces it).
    fn stop_started(&mut self) -> Result<(), String>;
    /// Start a child from `sidecar` and return its pid.
    fn start(&mut self, sidecar: &Sidecar) -> Result<u32, String>;
    /// Settle the owner after a committed or rolled-back transaction.
    fn finish(&mut self, act: Finish, sidecar: &Sidecar) -> Result<(), String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finish {
    Applied,
    RolledBack,
}

/// The supervisor's owner: it keeps the app child in the supervisor's `Option<Child>` and assigns
/// every child to the kill-on-close job.
struct SupervisedOwner<'a> {
    config: &'a Config,
    job: &'a Option<ChildJob>,
    child: &'a mut Option<Child>,
}

impl SwapOwner for SupervisedOwner<'_> {
    fn stop_current(&mut self) -> Result<(), String> {
        stop_child(self.child)?;
        let _ = fs::remove_file(app_pid_file(&self.config.data));
        Ok(())
    }

    fn stop_started(&mut self) -> Result<(), String> {
        // A child that would not stop is still running; saying "stopped" and starting a second one
        // would leave it untracked, holding the port the replacement needs.
        stop_child(self.child)?;
        let _ = fs::remove_file(app_pid_file(&self.config.data));
        Ok(())
    }

    fn start(&mut self, sidecar: &Sidecar) -> Result<u32, String> {
        if let Some(tracked) = self.child.as_ref() {
            return Err(format!(
                "a child (pid {}) is still tracked; refusing to start a second one",
                tracked.id()
            ));
        }
        let spawned = spawn_app(self.config, &app_exe(&self.config.install), sidecar, true)
            .map_err(|error| format!("cannot spawn the app: {error}"))?;
        if let Some(job) = self.job {
            if let Err(error) = job.assign(&spawned) {
                eprintln!(
                    "launch: warning: cannot put the app in the kill-on-close job ({error}); a killed supervisor could orphan it"
                );
            }
        }
        let pid = spawned.id();
        let _ = fs::write(app_pid_file(&self.config.data), pid.to_string());
        *self.child = Some(spawned);
        Ok(pid)
    }

    fn finish(&mut self, _act: Finish, _sidecar: &Sidecar) -> Result<(), String> {
        Ok(())
    }
}

/// Poll for a request and, when one is valid, run the transaction once.
pub(crate) fn poll_swap(
    config: &Config,
    job: &Option<ChildJob>,
    child: &mut Option<Child>,
    stop: &AtomicBool,
) -> SwapPoll {
    let request_path = swap_request(&config.install);
    let request = match read_swap_request(&request_path, now_ms()) {
        SwapRequestState::Missing => return SwapPoll::None,
        SwapRequestState::Invalid(reason) => {
            return refuse_request(config, None, format!("the request is unusable: {reason}"))
        }
        SwapRequestState::TooOld { age_ms, .. } => {
            return refuse_request(
                config,
                None,
                format!(
                    "the request is {age_ms} ms old; requests older than {SWAP_REQUEST_TIMEOUT_MS} ms are discarded"
                ),
            )
        }
        SwapRequestState::Valid(request) => request,
    };

    // C1: updates are signed by the release key, not the seed/baseline key. `validate_staged_update`
    // is the one place that choice is made.
    let pair = match validate_staged_update(
        &staged_exe(&config.install),
        &staged_sidecar(&config.install),
    ) {
        Ok(pair) => pair,
        Err(reason) => return refuse_request(config, None, reason),
    };
    if pair.sidecar.version != request.version {
        return refuse_request(
            config,
            Some(&pair.sidecar.sha256),
            format!(
                "the request names version {:?}, but the staged sidecar signs {:?}",
                request.version, pair.sidecar.version
            ),
        );
    }
    if !pair.sidecar.sha256.eq_ignore_ascii_case(&request.sha256) {
        return refuse_request(
            config,
            Some(&pair.sidecar.sha256),
            format!(
                "the request names sha256 {}, but the staged sidecar signs {}",
                request.sha256, pair.sidecar.sha256
            ),
        );
    }

    // A versioned install boots a version directory named by `current.txt`. The legacy swap below
    // installs over the flat exe and rotates baseline generations the pointer never reads: running
    // it would answer "applied" while the pointer still starts the old version. Fail closed until
    // the stager writes the version layout through `--install-version`.
    if !matches!(read_current_pointer(&config.install), Pointer::Missing) {
        return refuse_request(
            config,
            Some(&pair.sidecar.sha256),
            "this install runs from current.txt; the legacy swap would overwrite a file it never \
             boots. Stage the release into versions/<version>/ and install it with \
             --install-version"
                .to_string(),
        );
    }

    // A crash after the commit but before the result was written leaves the request behind. The
    // generation is already the staged pair, so answer `applied` instead of swapping it again.
    if current_generation_is(&config.install, &pair.sidecar) {
        eprintln!(
            "launch: the staged release {} is already the current generation; recording it",
            pair.sidecar.version
        );
        publish_result(
            config,
            &SwapResult::applied(pair.sidecar.version.clone(), &pair.sidecar.sha256, now_ms()),
        );
        return SwapPoll::Handled;
    }

    // The result belongs to this request: remove the previous one before the outcome is known.
    let _ = fs::remove_file(swap_result(&config.install));

    let version = pair.sidecar.version.clone();
    let mut owner = SupervisedOwner { config, job, child };
    let outcome = run_swap(config, &pair, &mut owner, stop);
    let at_ms = now_ms();
    let (result, poll) = match outcome {
        Ok(SwapAct::Applied) => {
            eprintln!("launch: update to {version} applied and healthy");
            (
                SwapResult::applied(version, &pair.sidecar.sha256, at_ms),
                SwapPoll::Swapped,
            )
        }
        Ok(SwapAct::RolledBack { reason }) => {
            eprintln!("launch: update to {version} rolled back: {reason}");
            (
                SwapResult::rolled_back(version, &pair.sidecar.sha256, at_ms, reason),
                SwapPoll::Swapped,
            )
        }
        Err(SwapError::Refused(reason)) => {
            eprintln!("launch: refused the update to {version}: {reason}");
            (
                SwapResult::refused_verified(&pair.sidecar.sha256, at_ms, reason),
                SwapPoll::Handled,
            )
        }
        Err(SwapError::Stopped(reason)) => {
            eprintln!("launch: the service is stopping; the update was abandoned: {reason}");
            // The request is consumed: a stop means "not now", not "retry the same update on the
            // next start". The operator has to ask again, which also revalidates the artifact.
            if let Err(error) = fs::remove_file(&request_path) {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!(
                        "launch: warning: cannot remove {}: {error}",
                        request_path.display()
                    );
                }
            }
            return SwapPoll::Stopped;
        }
        Err(SwapError::Failed(reason)) => {
            // The supervisor's `finish` is infallible and `Failed` is only the pre-install stop
            // failure, so nothing was replaced: the honest outcome is refused, not rolled back.
            // (A future fallible finish must not reuse this mapping; it would need a real rollback.)
            eprintln!("launch: CRITICAL: the update to {version} failed: {reason}");
            (
                SwapResult::refused_verified(&pair.sidecar.sha256, at_ms, reason),
                SwapPoll::Handled,
            )
        }
    };
    publish_result(config, &result);
    poll
}

/// Is `sidecar` already the `current` baseline generation?
fn current_generation_is(install: &Path, sidecar: &Sidecar) -> bool {
    match resolve_baseline(install) {
        BaselineChoice::Current(current) => {
            current.sidecar.version == sidecar.version
                && current.sidecar.sha256.eq_ignore_ascii_case(&sidecar.sha256)
        }
        BaselineChoice::Previous(_) | BaselineChoice::NeedsHuman(_) => false,
    }
}

/// Write the result, then remove the request. A failed result write must not leave a request behind
/// to be retried forever, so the removal happens either way and the write failure is loud.
fn publish_result(config: &Config, result: &SwapResult) {
    let result_path = swap_result(&config.install);
    if let Err(error) = write_swap_result(&result_path, result) {
        eprintln!(
            "launch: CRITICAL: cannot write {}: {error}",
            result_path.display()
        );
    }
    let request_path = swap_request(&config.install);
    if let Err(error) = fs::remove_file(&request_path) {
        if error.kind() != io::ErrorKind::NotFound {
            eprintln!(
                "launch: warning: cannot remove {}: {error}",
                request_path.display()
            );
        }
    }
}

/// Answer a request without swapping.
///
/// `sha256` is the verified staged pair's digest when validation got that far; a request that was
/// unusable before any artifact was read has none, and the result says so by omitting the field.
fn refuse_request(config: &Config, sha256: Option<&str>, reason: String) -> SwapPoll {
    eprintln!("launch: refusing the swap request: {reason}");
    let result = match sha256 {
        Some(sha256) => SwapResult::refused_verified(sha256, now_ms(), reason),
        None => SwapResult::refused(now_ms(), reason),
    };
    publish_result(config, &result);
    SwapPoll::Handled
}

/// The one swap transaction: stage `pair` as `pending`, stop the current child, install it, start a
/// child with the staged sidecar's release facts, require two matching health answers, then commit.
///
/// A failure starts a trusted generation again and returns [`SwapAct::RolledBack`]; the request is
/// still answered. `pending` is deleted on every failure path.
fn run_swap<O: SwapOwner>(
    config: &Config,
    pair: &StagedPair,
    owner: &mut O,
    stop: &AtomicBool,
) -> Result<SwapAct, SwapError> {
    if let Err(error) = discard_pending(&config.install) {
        return Err(SwapError::Refused(format!(
            "cannot clear the previous pending generation: {error}"
        )));
    }
    if let Err(error) = stage_pending(&config.install, &pair.exe, &pair.sidecar) {
        let _ = discard_pending(&config.install);
        return Err(SwapError::Refused(format!(
            "cannot stage the update: {error}"
        )));
    }

    if let Err(error) = owner.stop_current() {
        let _ = discard_pending(&config.install);
        return Err(SwapError::Failed(format!(
            "cannot stop the running app: {error}"
        )));
    }

    // A stop between stopping the app and replacing it abandons the update before anything on disk
    // changed; the next start runs the committed baseline.
    if stop.load(Ordering::SeqCst) {
        let _ = discard_pending(&config.install);
        return Err(SwapError::Stopped(
            "a stop arrived before the new pair was installed".to_owned(),
        ));
    }

    if let Err(error) = install_pending_over_app(&config.install, &pair.sidecar) {
        return Ok(roll_back(
            config,
            owner,
            &pair.sidecar.version,
            &pair.sidecar.sha256,
            format!("cannot install the staged binary: {error}"),
            stop,
        ));
    }

    if stop.load(Ordering::SeqCst) {
        let _ = discard_pending(&config.install);
        return Err(SwapError::Stopped(
            "a stop arrived after the new pair was installed and before it was started".to_owned(),
        ));
    }

    let pid = match owner.start(&pair.sidecar) {
        Ok(pid) => pid,
        Err(error) => {
            return Ok(roll_back(
                config,
                owner,
                &pair.sidecar.version,
                &pair.sidecar.sha256,
                format!("cannot start the new app: {error}"),
                stop,
            ))
        }
    };
    if !wait_healthy(
        config.port,
        &pair.sidecar.version,
        pid,
        HEALTH_TIMEOUT,
        || stop.load(Ordering::SeqCst),
    ) {
        if stop.load(Ordering::SeqCst) {
            if let Err(error) = owner.stop_started() {
                eprintln!("launch: warning: {error}");
            }
            let _ = discard_pending(&config.install);
            return Err(SwapError::Stopped(
                "a stop arrived while the new app was being probed".to_owned(),
            ));
        }
        return Ok(roll_back(
            config,
            owner,
            &pair.sidecar.version,
            &pair.sidecar.sha256,
            format!(
                "the new app (pid {pid}, version {}) did not answer /api/health twice within {}s",
                pair.sidecar.version,
                HEALTH_TIMEOUT.as_secs()
            ),
            stop,
        ));
    }

    if let Err(error) = commit_pending(&config.install) {
        return Ok(roll_back(
            config,
            owner,
            &pair.sidecar.version,
            &pair.sidecar.sha256,
            format!("cannot commit the baseline generation: {error}"),
            stop,
        ));
    }
    if let Err(error) = owner.finish(Finish::Applied, &pair.sidecar) {
        return Err(SwapError::Failed(format!(
            "the update was committed but the owner did not settle: {error}"
        )));
    }
    Ok(SwapAct::Applied)
}

/// Kill the failed candidate, discard `pending`, restore the whole trusted pair, start it, and
/// report the rollback. Any step that cannot complete is loud but does not pretend to be success.
///
/// The rollback outcome is published **before** the restored app is started. The app reads
/// `swap.result.json` while `ensure_state` runs, and a result written after its health probes would
/// lose the race to any reader of `/api/state`: the device would answer "started <old version>" for
/// a swap that actually rolled back. The supervisor overwrites this provisional answer with the
/// final one when the transaction returns, and both name the candidate that failed.
fn roll_back<O: SwapOwner>(
    config: &Config,
    owner: &mut O,
    failed_version: &str,
    failed_sha256: &str,
    reason: String,
    stop: &AtomicBool,
) -> SwapAct {
    eprintln!("launch: rolling back: {reason}");
    publish_result(
        config,
        &SwapResult::rolled_back(
            failed_version.to_owned(),
            failed_sha256,
            now_ms(),
            reason.clone(),
        ),
    );
    if let Err(error) = owner.stop_started() {
        // Restarting over a process that did not stop would leave it untracked and holding the
        // port. The result line is already published; say the rollback could not finish rather than
        // pretend it did.
        eprintln!("launch: CRITICAL: the failed candidate did not stop: {error}");
        return SwapAct::RolledBack {
            reason: format!("{reason}; and the failed candidate did not stop: {error}"),
        };
    }
    if let Err(error) = discard_pending(&config.install) {
        eprintln!("launch: warning: cannot discard the pending generation: {error}");
    }
    match start_current(config, owner, stop) {
        Ok(baseline) => {
            if let Err(error) = owner.finish(Finish::RolledBack, &baseline.sidecar) {
                eprintln!("launch: CRITICAL: the rollback did not settle: {error}");
            }
        }
        Err(error) => {
            eprintln!("launch: CRITICAL: cannot restart a trusted generation: {error}");
        }
    }
    SwapAct::RolledBack { reason }
}

/// Restore the resolved baseline and start one child from it, waiting for its health best-effort.
fn start_current<O: SwapOwner>(
    config: &Config,
    owner: &mut O,
    stop: &AtomicBool,
) -> Result<Baseline, String> {
    let baseline = restore_current_app(&config.install)?;
    let pid = owner.start(&baseline.sidecar)?;
    if !wait_healthy(
        config.port,
        &baseline.sidecar.version,
        pid,
        HEALTH_TIMEOUT,
        || stop.load(Ordering::SeqCst),
    ) {
        eprintln!(
            "launch: warning: the restored app (pid {pid}, version {}) did not answer health",
            baseline.sidecar.version
        );
    }
    Ok(baseline)
}

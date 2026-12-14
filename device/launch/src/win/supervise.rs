//! The supervisor loop and the app child it owns.
//!
//! Extracted from `win.rs` (tenth split cut): [`supervise`] starts and restarts the app from the
//! resolved baseline, polls for a swap request while it runs, and records failed starts so the
//! pointer can roll back. This module only owns the child process; every decision is a call into
//! the pure half in `summrise_launch`.

use super::*;

use super::swap::{poll_swap, SwapPoll};

/// The supervisor loop. Returns the exit code the SCM (or the console caller) should see.
///
/// The loop starts (and restarts) the app from the resolved baseline, and while it runs or waits it
/// polls for a swap request every [`SWAP_POLL_INTERVAL`]. A successful swap replaces the child in
/// place; the supervisor never exits to perform one.
pub fn supervise(config: &Config, stop: &AtomicBool) -> u32 {
    // F2: a `pending` generation was never proven by a probe. Delete it unread, before anything can
    // resolve it as a boot candidate.
    let leftover = generation_dir(&config.install, PENDING_DIR).exists();
    match discard_pending(&config.install) {
        Ok(()) if leftover => {
            eprintln!("launch: discarded an unproven pending baseline generation")
        }
        Ok(()) => {}
        Err(error) => eprintln!("launch: warning: cannot discard the pending generation: {error}"),
    }

    // THE SAFETY NET IS CHECKED BEFORE THE FIRST CHILD CAN FAIL. A channel update cannot replace
    // this launcher, so a registration written wrong by an old installer survives every release
    // that does not run a setup; the launcher repairs it whenever it starts, and the app does the
    // same after the update that restarted it. Best effort: a machine whose task cannot be
    // rewritten must still supervise the app it has.
    ensure_repair_task(config);

    // One job for this supervisor's lifetime. See `ChildJob`: closing it kills the app children, so
    // even an abrupt launcher death cannot orphan one and race the next boot for the port.
    let job = ChildJob::create();

    let mut budget = RestartBudget::new();
    let mut watch = StartWatch::new();
    let mut child: Option<Child> = None;
    let mut started = Instant::now();
    let mut last_code: u32;
    let mut restart_at: Option<Instant> = None;
    let mut last_poll: Option<Instant> = None;

    loop {
        if stop.load(Ordering::SeqCst) {
            if let Err(error) = stop_child(&mut child) {
                eprintln!("launch: warning: {error}; the kill-on-close job will finish it");
            }
            let _ = fs::remove_file(app_pid_file(&config.data));
            return 0;
        }

        // A request is polled even while the app is down or in a backoff: an update is how a device
        // that cannot start its current build gets a new one.
        let poll_due = last_poll.is_none_or(|at: Instant| at.elapsed() >= SWAP_POLL_INTERVAL);
        if poll_due {
            last_poll = Some(Instant::now());
            match poll_swap(config, &job, &mut child, stop) {
                SwapPoll::Swapped => {
                    started = Instant::now();
                    restart_at = None;
                    // The switch was health-checked by the transaction; the new pointer starts with
                    // a clean failure history, not the previous version's.
                    watch.on_stable();
                    // A legacy swap is an apply too: the registration the old install carried has
                    // to start the script beside the version that is now current.
                    ensure_repair_task(config);
                }
                SwapPoll::Stopped => {
                    if let Err(error) = stop_child(&mut child) {
                        eprintln!("launch: warning: {error}; the kill-on-close job will finish it");
                    }
                    let _ = fs::remove_file(app_pid_file(&config.data));
                    return 0;
                }
                SwapPoll::None | SwapPoll::Handled => {}
            }
        }

        if child.is_none() {
            if let Some(at) = restart_at {
                if Instant::now() < at {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                restart_at = None;
            }

            match start_supervised_child(config, &job, &mut child) {
                Ok(()) => started = Instant::now(),
                Err(error) => {
                    eprintln!("launch: cannot start the app: {error}");
                    last_code = 1;
                    if note_failed_start(config, &mut watch) {
                        // The pointer moved back to a known-good version: give it a whole budget.
                        budget = RestartBudget::new();
                        restart_at = None;
                        started = Instant::now();
                        continue;
                    }
                    if let Action::GiveUp = budget.on_child_exit(Duration::ZERO) {
                        eprintln!(
                            "launch: giving up after {MAX_RESTARTS} consecutive failed starts"
                        );
                        return last_code;
                    }
                    let next = next_restart_delay(&budget);
                    eprintln!("launch: restarting in {next} ms");
                    restart_at = Some(Instant::now() + Duration::from_millis(next));
                }
            }
        }

        let Some(running) = child.as_mut() else {
            continue;
        };
        match running.try_wait() {
            Ok(Some(status)) => {
                let _ = fs::remove_file(app_pid_file(&config.data));
                // A give-up is a failure, never a clean stop: zero and Windows' negative crash
                // codes both map to 1, so the SCM's failure actions can run.
                last_code = failure_code(status.code());
                let alive = started.elapsed();
                child = None;
                if alive < Duration::from_millis(STABLE_AFTER_MS) {
                    if note_failed_start(config, &mut watch) {
                        budget = RestartBudget::new();
                        restart_at = None;
                        started = Instant::now();
                        continue;
                    }
                } else {
                    watch.on_stable();
                }
                match budget.on_child_exit(alive) {
                    Action::RetryAfterMs(backoff) => {
                        eprintln!(
                            "launch: the app exited (code {last_code}); restarting in {backoff} ms"
                        );
                        restart_at = Some(Instant::now() + Duration::from_millis(backoff));
                    }
                    Action::GiveUp => {
                        eprintln!(
                            "launch: giving up after {MAX_RESTARTS} consecutive restarts; the app keeps failing"
                        );
                        return last_code;
                    }
                    Action::Start => {}
                }
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => {
                eprintln!("launch: cannot wait for the app: {error}");
                let _ = running.kill();
                let _ = running.wait();
                let _ = fs::remove_file(app_pid_file(&config.data));
                last_code = 1;
                child = None;
                if note_failed_start(config, &mut watch) {
                    budget = RestartBudget::new();
                    restart_at = None;
                    started = Instant::now();
                    continue;
                }
                if let Action::GiveUp = budget.on_child_exit(Duration::ZERO) {
                    eprintln!("launch: giving up after {MAX_RESTARTS} consecutive restarts");
                    return last_code;
                }
                let next = next_restart_delay(&budget);
                eprintln!("launch: restarting in {next} ms");
                restart_at = Some(Instant::now() + Duration::from_millis(next));
            }
        }
    }
}

/// Record one failed start; when the pointer rolled back, log it and tell the caller to reset.
///
/// The rollback itself is the pure half's rule ([`StartWatch`]) and one pointer write. This function
/// adds only the operator's sentence and the supervisor's decision to grant the restored version a
/// fresh restart budget.
fn note_failed_start(config: &Config, watch: &mut StartWatch) -> bool {
    match watch.on_failed_start(&config.install) {
        Ok(Some(rollback)) => {
            eprintln!(
                "launch: version {} failed to start twice in a row; rolled current.txt back to {}",
                rollback.from.as_deref().unwrap_or("<unnamed>"),
                rollback.to
            );
            true
        }
        Ok(None) => false,
        Err(error) => {
            eprintln!("launch: warning: the version rollback did not happen: {error}");
            false
        }
    }
}

/// The delay of the retry the budget just returned, for the caller's log and deadline.
fn next_restart_delay(budget: &RestartBudget) -> u64 {
    // `on_child_exit` already incremented the budget; index the table by the attempt it selected.
    let index = budget.attempts().saturating_sub(1) as usize;
    summrise_launch::RESTART_BACKOFF_MS
        .get(index)
        .copied()
        .unwrap_or(4_000)
}

/// Resolve where the app lives, repair a legacy install from its baseline, and start one child.
///
/// A versioned install is not repaired: a version directory whose bytes do not match its sidecar is
/// a failed start, and the failure budget rolls the pointer back. Repairing it would overwrite a
/// version directory, which is the one thing this layout forbids.
fn start_supervised_child(
    config: &Config,
    job: &Option<ChildJob>,
    child: &mut Option<Child>,
) -> Result<(), String> {
    let location = config.app()?;
    let (exe, sidecar) = match location {
        AppLocation::Version(version) => (version.exe, version.sidecar),
        AppLocation::Legacy { exe, baseline } => {
            let baseline = match baseline.generation {
                Generation::Previous => {
                    // `previous` booted because `current` was inconsistent; rebuild `current` from
                    // the trusted pair before spawning, exactly as the pre-versioned path did.
                    let restored = restore_from_previous_at_startup(&config.install)?;
                    eprintln!(
                        "launch: current baseline was unusable; restored the previous generation ({})",
                        restored.sidecar.version
                    );
                    restored
                }
                Generation::Current | Generation::Pending => baseline,
            };
            // Round 2: only this startup path records a self-repair. The rollback path uses
            // `restore_current_app` (silent), so a rolled-back swap keeps its own verdict.
            match verify_or_restore_at_startup(&config.install, &baseline) {
                Restore::Ok => {}
                Restore::Restored => eprintln!(
                    "launch: restored {} from the {} baseline",
                    exe.display(),
                    baseline.generation.label()
                ),
                Restore::NeedsHuman(reason) => return Err(format!("needs a human: {reason}")),
            }
            (exe, baseline.sidecar)
        }
    };

    let spawned = spawn_app(config, &exe, &sidecar, true)
        .map_err(|error| format!("cannot spawn the app: {error}"))?;
    if let Some(job) = job {
        if let Err(error) = job.assign(&spawned) {
            eprintln!(
                "launch: warning: cannot put the app in the kill-on-close job ({error}); a killed supervisor could orphan it"
            );
        }
    }
    let _ = fs::write(app_pid_file(&config.data), spawned.id().to_string());
    *child = Some(spawned);
    Ok(())
}

pub(super) fn spawn_app(
    config: &Config,
    exe: &Path,
    sidecar: &Sidecar,
    supervised: bool,
) -> io::Result<Child> {
    // The port is the child's first need, and the previous generation may still have connections in
    // the kernel: wait until a bind succeeds before spawning, or the child dies on WSAEADDRINUSE and
    // the health gate turns that into a rollback into the same window.
    if let Err(error) = summrise_launch::wait_for_bindable_port(config.port, SPAWN_PORT_WAIT) {
        eprintln!("launch: cannot start the app: {error}");
        return Err(io::Error::new(io::ErrorKind::AddrInUse, error));
    }
    // F6 and the channel fix: the running release is one fact. The app records the sidecar's
    // version, digest and channel rather than re-deriving any of them from its own compile time, so
    // state.json and /api/health report the channel the launcher actually booted.
    let mut command = Command::new(exe);
    command
        .args(app_arguments(config, sidecar))
        .current_dir(&config.install);
    if supervised {
        // The mark the app reads before it restarts after a panel enrollment or host.restart: argv
        // is caller-supplied, this says a supervisor will bring it back. A candidate probe and the
        // operator's standalone child are not marked: nothing restarts them.
        command.env("SUMMRISE_SUPERVISED", "1");
    }
    command.spawn()
}

/// Stop the app and prove it exited. A failed termination is returned, not discarded: the caller
/// must not install over a process that may still be running. The handle is put back on failure so
/// the next attempt can retry the kill; success reaps the child.
pub(super) fn stop_child(child: &mut Option<Child>) -> Result<(), String> {
    let Some(mut running) = child.take() else {
        return Ok(());
    };
    let pid = running.id();
    let _ = running.kill();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match running.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                *child = Some(running);
                return Err(format!(
                    "the app (pid {pid}) did not exit within 5 s of the stop; refusing to install over it"
                ));
            }
            Err(error) => {
                *child = Some(running);
                return Err(format!("cannot wait for the app (pid {pid}): {error}"));
            }
        }
    }
}

//! The command entry points: apply, install-version and migrate.
//!
//! Extracted from `win.rs` (twelfth split cut): the modes that act on an install -- `--apply`
//! installs a staged pair and hands the install back to its owner, `--install-version` stages and
//! probes a version before one pointer write, and `--migrate` moves a flat install to the versioned
//! layout. This module owns the mode dispatch; every decision is a call into the pure half in
//! `summrise_launch`.

use super::*;

/// `--apply <staged> <sidecar>`: the operator-only manual entry point.
///
/// It does what `--install-version` does — verify the pair, stage the version directory, prove the
/// candidate on a scratch port, and make one atomic pointer write — and then, as before, hands the
/// install back to its owner: the SCM service is started again so it reads the new pointer, or with
/// no service a standalone child is left serving it. A failed probe leaves `current.txt` where it
/// was and never stops the running service.
pub fn apply(config: &Config, staged: &Path, sidecar_path: &Path) -> ExitCode {
    let pair = match validate_staged_update(staged, sidecar_path) {
        Ok(pair) => pair,
        Err(error) => return fail(&error),
    };
    // The operator is the last resort: a digest this device rolled back does not block `--apply`, but
    // it is named loudly and audited before the transaction starts. A state document that cannot be
    // read is reported too — silence would be the bypass this check exists to close (review I3).
    match summrise_launch::remembered_rollback(&config.data, &pair.sidecar.sha256) {
        Ok(Some(artifact)) => {
            eprintln!(
                "launch: warning: {} was rolled back on this device (version {}, at {} ms); \
                 --apply is an operator override and will install it anyway",
                pair.sidecar.sha256, artifact.version, artifact.at_ms
            );
            if let Err(error) = summrise_launch::append_operator_rollback_event(
                &config.data,
                &pair.sidecar.version,
                &pair.sidecar.sha256,
                artifact.at_ms,
            ) {
                // The audit is evidence, not a precondition: refusing here would make the last
                // resort unavailable exactly when the disk is the thing that is wrong. It is loud.
                eprintln!(
                    "launch: CRITICAL: the operator override of {} could not be audited: {error}",
                    pair.sidecar.sha256
                );
            }
        }
        Ok(None) => {}
        Err(error) => eprintln!(
            "launch: warning: cannot apply the rollback guard: {error}; \
             --apply is the operator's last resort and continues"
        ),
    }
    let service = match open_installed_service(
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::START,
    ) {
        Ok(service) => service,
        Err(error) => return exit_for(Err(error)),
    };

    // The candidate is proven before the owner is touched: the probe runs from a copy of the data
    // directory on a scratch port, so a build that cannot serve costs a refusal, not an outage.
    let name = pair.sidecar.version.clone();
    if let Err(error) = validate_version_name(&name) {
        return fail(&format!(
            "the sidecar's version {name:?} cannot name a version directory: {error}"
        ));
    }
    let prepared = match prepare_version(config, &name, &pair, &CandidateProbe::default()) {
        Ok(version) => version,
        Err(error) => {
            // `current.txt` never moved and the live child was never stopped.
            return exit_for(Err(error));
        }
    };

    // The switch is one pointer write under the supervisor lock: no supervisor may start half-way
    // through a stop/start cycle. The owner is stopped first because it holds the lock.
    if let Err(error) = stop_owner(config, &service) {
        return exit_for(Err(error));
    }
    let switched = match SupervisorLock::acquire(&config.install) {
        Ok(lock) => {
            let result = commit_version(&config.install, &prepared);
            drop(lock);
            result
        }
        Err(error) => return fail(&error),
    };
    match switched {
        Ok(installed) => {
            eprintln!(
                "launch: version {} is current{}",
                installed.version.name,
                match installed.previous.as_deref() {
                    Some(previous) => format!(" (previous: {previous})"),
                    None => String::new(),
                }
            );
            // The same apply-time check as `--install-version`: the task is part of the install
            // the switch just made current, and it must start the script beside this version.
            ensure_repair_task(config);
            match start_after_apply(config, &service) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => exit_for(Err(error)),
            }
        }
        Err(error) => {
            // `commit_version` writes the pointer last; a failure there leaves the old one in place.
            eprintln!("launch: the switch failed; current.txt was not moved: {error}");
            if let Err(restart) = start_after_apply(config, &service) {
                eprintln!("launch: CRITICAL: the old version did not restart: {restart}");
            }
            ExitCode::from(1)
        }
    }
}

/// Hand the install back to whichever owner `--apply` found, from whatever the pointer now says.
fn start_after_apply(config: &Config, service: &Option<Service>) -> Result<(), String> {
    let location = config.app()?;
    if let Some(service) = service {
        start_service(service)?;
        let pid = wait_for_pid_file(&app_pid_file(&config.data), Duration::from_secs(30))
            .ok_or_else(|| "the service started but its app did not write a pid".to_string())?;
        if !wait_healthy(
            config.port,
            &location.sidecar().version,
            pid,
            HEALTH_TIMEOUT,
            || false,
        ) {
            return Err(format!(
                "the service started but its app (pid {pid}) did not become healthy on version {}",
                location.sidecar().version
            ));
        }
        Ok(())
    } else {
        // Console mode: leave a standalone child serving the current pointer, exactly as `--apply`
        // did before the versioned layout.
        let spawned = spawn_app(config, location.exe(), location.sidecar(), true)
            .map_err(|error| format!("the pointer moved but the app cannot start: {error}"))?;
        let _ = fs::write(app_pid_file(&config.data), spawned.id().to_string());
        Ok(())
    }
}

/// `--install-version <version-dir> <sidecar> [--restart]`: verify the pair, prove the candidate,
/// move the pointer, and — with `--restart` — make the running process follow it.
///
/// Without `--restart` this is pointer-only: the running service keeps serving the old version
/// until its owner restarts it. With `--restart` the launcher also restarts the owner and requires
/// the restarted process to report the installed version (the same effects `--apply` uses). A
/// failure exits non-zero and leaves `current.txt`/`previous.txt` where the commit put them, so the
/// operator can still roll back with one pointer write.
pub(super) fn install_version_mode(
    config: &Config,
    dir: &Path,
    sidecar_path: &Path,
    restart: bool,
) -> ExitCode {
    let Some(name) = dir.file_name().and_then(OsStr::to_str) else {
        return fail(&format!(
            "--install-version needs a directory with a plain name: {}",
            dir.display()
        ));
    };
    let exe = dir.join(APP_EXE);
    let pair = match validate_install_version(&exe, sidecar_path) {
        Ok(pair) => pair,
        Err(error) => return fail(&error),
    };
    let probe = CandidateProbe::default();
    let installed = if restart {
        let service = match open_installed_service(
            ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::START,
        ) {
            Ok(service) => service,
            Err(error) => return exit_for(Err(error)),
        };
        let host = InstalledOwner {
            service,
            child: RefCell::new(None),
        };
        summrise_launch::install_version_and_restart(config, name, &pair, &probe, &host)
    } else {
        summrise_launch::install_version(config, name, &pair, &probe)
    };
    match installed {
        Ok(installed) => {
            eprintln!(
                "launch: version {} is current{}",
                installed.version.name,
                match installed.previous.as_deref() {
                    Some(previous) => format!(" (previous: {previous})"),
                    None => String::new(),
                }
            );
            // The apply that this pointer transaction performed is the other moment a registration
            // can be stale: the machine may have run for months without a reboot since the
            // installer that wrote it. Check it while the version is being switched, not only when
            // this launcher next starts.
            ensure_repair_task(config);
            ExitCode::SUCCESS
        }
        Err(error) => exit_for(Err(error)),
    }
}

/// `--migrate-layout`: the installer's one-time move from the flat layout to `versions/<name>/`.
///
/// The decision and the filesystem transaction live in [`summrise_launch::migrate_layout`]; this
/// mode supplies the OS effects: the SCM service when one is registered, a console supervisor
/// otherwise.
pub(super) fn migrate_layout_mode(config: &Config, sidecar: Option<&Path>) -> ExitCode {
    let service = match open_installed_service(
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::START,
    ) {
        Ok(service) => service,
        Err(error) => return exit_for(Err(error)),
    };
    let host = InstalledOwner {
        service,
        child: RefCell::new(None),
    };
    match migrate_layout(
        config,
        sidecar,
        &[LAUNCHER_PUBKEY_HEX, RELEASE_PUBKEY_HEX],
        &host,
    ) {
        Ok(Migration::AlreadyMigrated { current }) => {
            eprintln!(
                "launch: {} already exists ({}); the install is already on the versioned layout",
                current_pointer(&config.install).display(),
                match current {
                    Pointer::Version(name) => format!("version {name}"),
                    Pointer::Missing => "no version".to_string(),
                    Pointer::Invalid(reason) => format!("unusable: {reason}"),
                }
            );
            ExitCode::SUCCESS
        }
        Ok(Migration::Migrated { version }) => {
            eprintln!(
                "launch: migrated the flat install into {}; {} names it",
                version.dir.display(),
                current_pointer(&config.install).display()
            );
            ExitCode::SUCCESS
        }
        Err(error) => exit_for(Err(error)),
    }
}

/// The owner a migration restarts: the SCM service when this tree has one, else a console child.
struct InstalledOwner {
    service: Option<Service>,
    /// The console child this mode started, so a failed migration can stop it before returning to
    /// the flat layout. The service owns its child through the SCM and needs no such handle.
    child: RefCell<Option<Child>>,
}

impl MigrationHost for InstalledOwner {
    fn restart(&self, config: &Config) -> Result<u32, String> {
        if let Some(service) = &self.service {
            stop_service(service)?;
            start_service(service)?;
            return wait_for_pid_file(&app_pid_file(&config.data), Duration::from_secs(30))
                .ok_or_else(|| "the service started but its app did not write a pid".to_string());
        }
        // Console mode: stop the child this mode started (if any) and any supervisor still
        // running, then start a child from whatever current.txt now names.
        if let Some(mut child) = self.child.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        stop_console_owner(config)?;
        let location = config.app()?;
        let spawned = spawn_app(config, location.exe(), location.sidecar(), true)
            .map_err(|error| format!("cannot start {}: {error}", location.exe().display()))?;
        let pid = spawned.id();
        let _ = fs::write(app_pid_file(&config.data), pid.to_string());
        *self.child.borrow_mut() = Some(spawned);
        Ok(pid)
    }

    fn require_healthy(&self, config: &Config, version: &str, pid: u32) -> Result<(), String> {
        if wait_healthy(config.port, version, pid, HEALTH_TIMEOUT, || false) {
            Ok(())
        } else {
            Err(format!(
                "the restarted app (pid {pid}, version {version}) did not answer /api/health twice \
                 within {}s",
                HEALTH_TIMEOUT.as_secs()
            ))
        }
    }
}

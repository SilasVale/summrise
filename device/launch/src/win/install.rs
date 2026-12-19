//! Installing and uninstalling the Windows service, with the SCM failure actions that keep a
//! failed supervisor from staying down.
//!
//! Extracted from `win.rs` (the last cut): `install` and `uninstall` stay public and the parent
//! imports them for `entry`; the helpers keep the parent's reach through `pub(super)`.
//!
//! `install` also owns the automatic migration from the legacy `C:\ProgramData\Summrise` data
//! root to `<install>\data`: copy/verify/rename through `summrise_launch::migrate_data_dir`, then
//! register and start the service on the new root. A failure after the move restores the previous
//! service registration against the untouched legacy tree and rolls the new target back.

use super::*;

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// Install / uninstall
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// `--install-service`: give the install a baseline generation, create the service (or point an
/// existing one at this binary), and configure the SCM failure actions that restart a supervisor
/// which exits without being asked. Idempotent, so an installer can run it on every launch.
///
/// The baseline comes first and is a hard gate (NEW-1): a service that starts into `NeedsHuman`
/// would be an install that reported success and served nothing. If no generation can be produced
/// this returns an error before the service manager is opened, so nothing is registered or
/// reconfigured.
///
/// With `--migrate-from <legacy>`, the legacy data directory is migrated into `config.data`
/// before the token is minted or the service is registered. The migration transaction leaves the
/// legacy source untouched as the backup/rollback copy; the installer removes it after the
/// migrated service has answered health.
pub fn install(
    config: &Config,
    seed_sidecar: Option<&Path>,
    replace_baseline: bool,
    migrate_from: Option<&Path>,
    console: Option<&ConsoleLink>,
) -> Result<(), String> {
    match ensure_baseline(
        &config.install,
        seed_sidecar,
        LAUNCHER_PUBKEY_HEX,
        replace_baseline,
    )? {
        BaselineInstall::Kept => {}
        BaselineInstall::Migrated => eprintln!(
            "launch: migrated the pre-generation baseline into {}",
            generation_dir(&config.install, CURRENT_DIR).display()
        ),
        BaselineInstall::Replaced => eprintln!(
            "launch: replaced baseline/current from the installer's pair; the previous generation is baseline/previous"
        ),
        BaselineInstall::Seeded => eprintln!(
            "launch: seeded {} from {} and the installer's sidecar",
            generation_dir(&config.install, CURRENT_DIR).display(),
            app_exe(&config.install).display()
        ),
    }

    // A service that already existed is restored against the legacy data on a failed migration;
    // a fresh install's newly created service is deleted instead.
    let service_existed = open_installed_service(ServiceAccess::QUERY_STATUS)
        .map(|service| service.is_some())
        .unwrap_or(false);

    let migration = match migrate_from.filter(|source| !source.as_os_str().is_empty()) {
        Some(source) => {
            let migration = migrate_data_dir(source, &config.data, &data::WindowsDataHost)
                .map_err(|error| {
                    format!(
                        "data migration from {} to {} failed: {error}",
                        source.display(),
                        config.data.display()
                    )
                })?;
            report_migration(&migration);
            Some(migration)
        }
        None => None,
    };

    let installed = install_after_migration(config, seed_sidecar, console, migration.as_ref());
    match installed {
        Ok(()) => {
            if let Some(migration) = migration {
                migration.finalize();
            }
            Ok(())
        }
        Err(error) => {
            let Some(migration) = migration else {
                return Err(error);
            };
            if !migration.migrated() {
                // The target already held install-managed data; there is no new tree to undo.
                migration.finalize();
                return Err(error);
            }
            let source = migration.source().map(Path::to_path_buf);
            let service_rollback = if service_existed {
                rollback_service_to_legacy(config, source.as_deref())
            } else {
                uninstall().map_err(|rollback| {
                    format!("cannot remove the service created by the failed install: {rollback}")
                })
            };
            match service_rollback {
                Ok(()) => match migration.rollback() {
                    Ok(()) => Err(format!(
                        "{error}; the data migration was rolled back, the legacy data at {} is \
                         intact, and the previous service registration was restored",
                        source
                            .as_deref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "the legacy path".to_string())
                    )),
                    Err(rollback) => Err(format!(
                        "{error}; the service was restored but rolling back the migrated data \
                         failed: {rollback}; the legacy data remains intact"
                    )),
                },
                Err(rollback) => Err(format!(
                    "{error}; rollback could not restore the service registration: {rollback}; \
                     the migrated data was kept at {} and the legacy data remains at {} for \
                     manual recovery",
                    config.data.display(),
                    source
                        .as_deref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "the legacy path".to_string())
                )),
            }
        }
    }
}

fn report_migration(migration: &DataMigration) {
    match migration.outcome() {
        DataMigrationOutcome::NothingToMigrate { target } => eprintln!(
            "launch: no legacy data directory to migrate; using {}",
            target.display()
        ),
        DataMigrationOutcome::AlreadyMigrated { source, target } => eprintln!(
            "launch: data layout already migrated from {} to {}; nothing moved",
            source.display(),
            target.display()
        ),
        DataMigrationOutcome::Migrated {
            source,
            target,
            files,
            bytes,
        } => eprintln!(
            "launch: migrated {bytes} bytes in {files} files from {} to {}; the legacy root stays \
             as the rollback copy until the migrated service is healthy",
            source.display(),
            target.display()
        ),
    }
}

/// The post-migration installation body: persist the deployment link, mint/protect the install
/// data root, register and start the service, and prove migrated data serves.
fn install_after_migration(
    config: &Config,
    seed_sidecar: Option<&Path>,
    console: Option<&ConsoleLink>,
    migration: Option<&DataMigration>,
) -> Result<(), String> {
    match ensure_install_token(&config.data) {
        Ok(true) => eprintln!(
            "launch: minted the install token at {}",
            install_token(&config.data).display()
        ),
        Ok(false) => {}
        Err(error) => return Err(error),
    }
    // The link is written after `<data>` is protected so the file inherits the safe DACL.
    persist_console_link(config, console)?;
    if ensure_layout_marker(&config.data)? {
        eprintln!(
            "launch: recorded the install-data layout marker at {}",
            summrise_launch::layout_marker_path(&config.data).display()
        );
    }

    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot resolve the launcher's own path: {error}"))?;
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|error| format!("cannot open the service manager: {error}"))?;
    let info = service_info(config, &exe);

    let service = match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_STATUS | ServiceAccess::START,
    ) {
        Ok(service) => {
            service
                .change_config(&info)
                .map_err(|error| format!("cannot update service {SERVICE_NAME}: {error}"))?;
            service
        }
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => manager
            .create_service(
                &info,
                ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_STATUS | ServiceAccess::START,
            )
            .map_err(|error| format!("cannot create service {SERVICE_NAME}: {error}"))?,
        Err(error) => return Err(format!("cannot open service {SERVICE_NAME}: {error}")),
    };
    service
        .set_description(SERVICE_DESCRIPTION)
        .map_err(|error| format!("cannot describe service {SERVICE_NAME}: {error}"))?;
    set_failure_actions(&service)?;

    let status = service
        .query_status()
        .map_err(|error| format!("cannot query service {SERVICE_NAME}: {error}"))?;
    if status.current_state != ServiceState::Running {
        start_service(&service)?;
    }
    eprintln!(
        "launch: service {SERVICE_NAME} is installed for {} on port {}",
        config.install.display(),
        config.port
    );

    if migration.is_some_and(DataMigration::migrated) {
        verify_migrated_service(config, seed_sidecar)?;
    }
    Ok(())
}

/// Prove the service started against migrated data before the installer removes the legacy root.
fn verify_migrated_service(config: &Config, seed_sidecar: Option<&Path>) -> Result<(), String> {
    let version = expected_service_version(config, seed_sidecar)?;
    let pid = wait_for_pid_file(&app_pid_file(&config.data), Duration::from_secs(30)).ok_or_else(
        || {
            format!(
                "the service started on migrated data but wrote no {}",
                app_pid_file(&config.data).display()
            )
        },
    )?;
    if wait_healthy(config.port, &version, pid, HEALTH_TIMEOUT, || false) {
        eprintln!(
            "launch: migrated data serves: {SERVICE_NAME} answered /api/health twice for version \
             {version} (pid {pid})"
        );
        Ok(())
    } else {
        Err(format!(
            "the service started on migrated data but /api/health did not report version {version} \
             with pid {pid} twice within {}s",
            HEALTH_TIMEOUT.as_secs()
        ))
    }
}

/// The version a restarted service should report after migration: the current pointer when the
/// install is versioned, else the installer's seed sidecar, else the boot baseline's sidecar.
fn expected_service_version(
    config: &Config,
    seed_sidecar: Option<&Path>,
) -> Result<String, String> {
    match read_current_pointer(&config.install) {
        Pointer::Version(version) => return Ok(version),
        Pointer::Invalid(reason) => {
            return Err(format!(
                "cannot verify migrated data: {} is unusable ({reason})",
                current_pointer(&config.install).display()
            ))
        }
        Pointer::Missing => {}
    }
    if let Some(seed) = seed_sidecar {
        if let Ok(sidecar) = load_sidecar(seed) {
            return Ok(sidecar.version);
        }
    }
    load_sidecar(&baseline_sidecar(&config.install))
        .map(|sidecar| sidecar.version)
        .map_err(|error| {
            format!("cannot determine the version the migrated service should report: {error}")
        })
}

/// Restore the SCM registration to the legacy data root after a failed migration step and start it
/// again, so a failed upgrade leaves the old device serving.
fn rollback_service_to_legacy(config: &Config, source: Option<&Path>) -> Result<(), String> {
    let source = source.ok_or_else(|| {
        "the migration did not record the legacy data directory to restore".to_string()
    })?;
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| format!("cannot open the service manager: {error}"))?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::CHANGE_CONFIG
                | ServiceAccess::QUERY_STATUS
                | ServiceAccess::STOP
                | ServiceAccess::START,
        )
        .map_err(|error| format!("cannot open service {SERVICE_NAME} for rollback: {error}"))?;
    stop_service(&service)?;
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot resolve the launcher's own path: {error}"))?;
    let legacy = Config {
        install: config.install.clone(),
        data: source.to_path_buf(),
        port: config.port,
    };
    service
        .change_config(&service_info(&legacy, &exe))
        .map_err(|error| {
            format!("cannot restore service {SERVICE_NAME} to legacy data: {error}")
        })?;
    set_failure_actions(&service)?;
    start_service(&service)?;
    eprintln!(
        "launch: rollback restored {SERVICE_NAME} to the legacy data directory {}",
        source.display()
    );
    Ok(())
}

/// F5/I4: the SCM restarts **the supervisor** when it exits unexpectedly (three restarts, five
/// seconds apart, resetting after an hour). It does not see the app's hang: the app's watchdog exits
/// its own process after two missed health probes, and the supervisor — which owns the child — sees
/// that exit and restarts it within its own budget. The SCM's actions are the layer above: they run
/// when the supervisor itself gives up and exits nonzero, not when the app does.
pub(super) fn set_failure_actions(service: &Service) -> Result<(), String> {
    let action = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: SERVICE_RESTART_DELAY,
    };
    let actions = ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(SERVICE_FAILURE_RESET),
        reboot_msg: None,
        command: None,
        actions: Some(vec![action; SERVICE_RESTART_COUNT]),
    };
    service
        .update_failure_actions(actions)
        .map_err(|error| format!("cannot configure failure actions for {SERVICE_NAME}: {error}"))?;
    // A supervisor that gives up reports SERVICE_STOPPED with a nonzero service exit code. Without
    // this flag the SCM treats that as a normal stop and runs no failure action, so the one failure
    // the design cares about (the app keeps failing) would leave the service down.
    if let Err(error) = service.set_failure_actions_on_non_crash_failures(true) {
        eprintln!(
            "launch: warning: cannot enable failure actions on non-crash exits for {SERVICE_NAME}: {error}"
        );
    }
    Ok(())
}

/// `--uninstall-service`: stop and delete the service. Removing one that is not there is success.
pub fn uninstall() -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| format!("cannot open the service manager: {error}"))?;
    let service = match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::STOP | ServiceAccess::QUERY_STATUS | ServiceAccess::DELETE,
    ) {
        Ok(service) => service,
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            eprintln!("launch: service {SERVICE_NAME} is not installed");
            return Ok(());
        }
        Err(error) => return Err(format!("cannot open service {SERVICE_NAME}: {error}")),
    };
    stop_service(&service)?;
    service
        .delete()
        .map_err(|error| format!("cannot delete service {SERVICE_NAME}: {error}"))?;
    eprintln!("launch: service {SERVICE_NAME} was removed");
    Ok(())
}

pub(super) fn service_info(config: &Config, exe: &Path) -> ServiceInfo {
    ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.to_path_buf(),
        // C3: one spelling of the service's argv, shared with the tests. `--data` is also where the
        // app looks for `console.json`, so the deployment link and the service cannot name two
        // directories.
        launch_arguments: service_launch_arguments(&config.install, &config.data, config.port),
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    }
}

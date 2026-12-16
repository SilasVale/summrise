//! Installing and uninstalling the Windows service, with the SCM failure actions that keep a
//! failed supervisor from staying down.
//!
//! Extracted from `win.rs` (the last cut): `install` and `uninstall` stay public and the parent
//! imports them for `entry`; the helpers keep the parent's reach through `pub(super)`.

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
pub fn install(
    config: &Config,
    seed_sidecar: Option<&Path>,
    replace_baseline: bool,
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

    match ensure_install_token(&config.data) {
        Ok(true) => eprintln!(
            "launch: minted the install token at {}",
            install_token(&config.data).display()
        ),
        Ok(false) => {}
        Err(error) => return Err(error),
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

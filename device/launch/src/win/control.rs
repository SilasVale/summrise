//! Service control: open the installed service, stop or start it, and wait for the state to settle.
//!
//! Extracted from `win.rs`. The supervisor, the swap path and the install modes control the
//! service through these, so they keep the parent's reach through `pub(super)`.

use super::*;

pub(super) fn open_installed_service(access: ServiceAccess) -> Result<Option<Service>, String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| format!("cannot open the service manager: {error}"))?;
    match manager.open_service(SERVICE_NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            Ok(None)
        }
        Err(error) => Err(format!("cannot open service {SERVICE_NAME}: {error}")),
    }
}

pub(super) fn stop_service(service: &Service) -> Result<(), String> {
    let status = service
        .query_status()
        .map_err(|error| format!("cannot query service {SERVICE_NAME}: {error}"))?;
    if status.current_state == ServiceState::Stopped {
        return Ok(());
    }
    if let Err(error) = service.stop() {
        let already_stopped = matches!(
            &error,
            windows_service::Error::Winapi(io) if io.raw_os_error() == Some(1062)
        );
        if !already_stopped {
            return Err(format!("cannot stop service {SERVICE_NAME}: {error}"));
        }
    }
    wait_for_service_state(service, ServiceState::Stopped, Duration::from_secs(30))
}

pub(super) fn start_service(service: &Service) -> Result<(), String> {
    let status = service
        .query_status()
        .map_err(|error| format!("cannot query service {SERVICE_NAME}: {error}"))?;
    if status.current_state == ServiceState::Running {
        return Ok(());
    }
    let no_arguments: [OsString; 0] = [];
    if let Err(error) = service.start(&no_arguments) {
        let already_running = matches!(
            &error,
            windows_service::Error::Winapi(io) if io.raw_os_error() == Some(1056)
        );
        if !already_running {
            return Err(format!("cannot start service {SERVICE_NAME}: {error}"));
        }
    }
    wait_for_service_state(service, ServiceState::Running, Duration::from_secs(30))
}

pub(super) fn wait_for_service_state(
    service: &Service,
    wanted: ServiceState,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        let status = service
            .query_status()
            .map_err(|error| format!("cannot query service {SERVICE_NAME}: {error}"))?;
        if status.current_state == wanted {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "service {SERVICE_NAME} did not reach {wanted:?} within {}s (currently {:?})",
                timeout.as_secs(),
                status.current_state
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

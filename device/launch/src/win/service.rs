//! The Windows service lifecycle: the single-instance guard, the console supervisor, the SCM
//! entry points, and the status reports.
//!
//! Extracted from `win.rs`. The items keep the reach they had in the parent through
//! `pub(super)`; `entry` in `win/cli.rs` calls the two supervisor entry points.

use super::*;

/// The supervisor's single-instance guard (NEW-2).
///
/// Two supervisors for one install would both poll `swap.request.json` and both run the swap
/// transaction, racing `pending`, `current` and `previous`. The request file cannot arbitrate that:
/// both processes can consume it. A named mutex can, because the name is the install and Windows
/// ownership is exclusive. `Global\` (not `Local\`) is deliberate: the service runs in session 0 and
/// an operator's console supervisor in another session, and those must exclude each other too.
///
/// The name carries a digest of the normalized install path, so two different installs never block
/// each other. A mutex is released by the kernel when the last handle closes, including on a crash,
/// so a killed supervisor cannot leave a lock behind.
pub(super) struct SupervisorLock(HANDLE);

impl SupervisorLock {
    pub(super) fn acquire(install: &Path) -> Result<SupervisorLock, String> {
        let canonical = fs::canonicalize(install).unwrap_or_else(|_| install.to_path_buf());
        // Windows paths are case-insensitive; the hash must be too, or `D:\Summrise` and
        // `d:\summrise` would be two mutexes for one install.
        let normalized = canonical
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        let name = format!(
            "Global\\SummriseLaunch.Supervisor.{}",
            &sha256_bytes(normalized.as_bytes())[..32]
        );
        let wide: Vec<u16> = std::ffi::OsStr::new(&name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // SAFETY: `wide` is a NUL-terminated UTF-16 string (the name is built from a digest and
        // cannot contain an interior NUL), and a NULL security descriptor is allowed; the handle
        // is checked below and closed on the failure path.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if handle == 0 {
            return Err(format!(
                "cannot create the single-instance mutex {name} ({}); refusing to supervise without it",
                io::Error::last_os_error()
            ));
        }
        // `CreateMutexW` opens an existing mutex as well as creating a new one; the error code is
        // the only way to tell the two apart.
        // SAFETY: no arguments; read immediately after CreateMutexW, before any other Win32 call
        // could overwrite this thread's last-error value.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` is the live mutex handle just returned (non-zero, checked above); it
            // is closed exactly once here and never used again.
            unsafe { CloseHandle(handle) };
            return Err(format!(
                "another supervisor already owns {name} for this install ({}). One supervisor per \
                 install is allowed: stop the console `run` or the {SERVICE_NAME} service before \
                 starting another.",
                install.display()
            ));
        }
        Ok(SupervisorLock(handle))
    }
}

impl Drop for SupervisorLock {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the mutex handle this struct owns; Drop runs once, so the handle is
        // closed exactly once and never used afterwards.
        unsafe { CloseHandle(self.0) };
    }
}

/// The console supervisor: `summrise-launch run`.
pub fn run_console(config: &Config) -> ExitCode {
    // The lock is taken before the pid file so a rejected second supervisor cannot overwrite the
    // running one's liveness record.
    let _lock = match SupervisorLock::acquire(&config.install) {
        Ok(lock) => lock,
        Err(error) => return exit_for(Err(error)),
    };
    if let Err(error) = fs::create_dir_all(&config.data) {
        eprintln!(
            "launch: cannot create the data directory {}: {error}",
            config.data.display()
        );
        return ExitCode::from(1);
    }
    let pid_file = launcher_pid_file(&config.data);
    let _ = fs::write(&pid_file, std::process::id().to_string());
    let stop = AtomicBool::new(false);
    let code = supervise(config, &stop);
    let _ = fs::remove_file(&pid_file);
    ExitCode::from(code.min(u8::MAX as u32) as u8)
}

/// The service entry: hand control to the SCM dispatcher, which calls [`service_main`] on its own
/// thread when the process really was started by the SCM. A console invocation fails fast here.
///
/// `name` is the SCM's name for this service, taken from `--service-name` when a registration other
/// than our installer's created it (see [`summrise_launch::parse_service_args`]).
pub fn run_service_entry(name: &str) -> ExitCode {
    match windows_service::service_dispatcher::start(name, ffi_service_main) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "launch: the SCM did not start this process ({error}); run `summrise-launch run` for a console session"
            );
            ExitCode::from(1)
        }
    }
}

pub(super) fn service_main(_arguments: Vec<OsString>) {
    let (name, launcher_args) = match service_arguments() {
        Ok(parts) => parts,
        Err(error) => {
            // Without a valid name there is no dispatcher table entry to report through.
            eprintln!("launch: cannot read the service arguments: {error}");
            return;
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    // The handler runs on the SCM's thread and needs the status handle `register` returns, so the
    // handle is installed into this slot immediately after registering. A stop that arrives before
    // that store sets the flag and skips the pending report; the main loop still stops promptly.
    let pending_status = Arc::new(Mutex::new(None));
    let pending_for_handler = Arc::clone(&pending_status);
    let checkpoint = Arc::new(AtomicU32::new(0));
    let checkpoint_for_handler = Arc::clone(&checkpoint);
    let handler = move |control| -> ServiceControlHandlerResult {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                signal.store(true, Ordering::SeqCst);
                // Tell the SCM the stop is in progress before the supervisor's cooperative shutdown
                // runs; without STOP_PENDING a slow swap could be killed at the 5 s timeout.
                let next = checkpoint_for_handler.fetch_add(1, Ordering::SeqCst) + 1;
                if let Some(handle) = *pending_for_handler
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                {
                    report_pending(&handle, next);
                }
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };
    let status_handle = match service_control_handler::register(&name, handler) {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("launch: cannot register the service control handler for {name}: {error}");
            return;
        }
    };
    *pending_status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(status_handle);
    let config = match config_from_args(&launcher_args) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("launch: cannot read the service arguments: {error}");
            report(
                &status_handle,
                ServiceState::Stopped,
                ServiceExitCode::ServiceSpecific(2),
            );
            return;
        }
    };
    // NEW-2: the same per-install lock the console takes. A service started beside a console
    // supervisor (or a second SCM instance) stops here instead of racing the swap transaction.
    let _lock = match SupervisorLock::acquire(&config.install) {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("launch: {error}");
            report(
                &status_handle,
                ServiceState::Stopped,
                ServiceExitCode::ServiceSpecific(1),
            );
            return;
        }
    };
    report(
        &status_handle,
        ServiceState::Running,
        ServiceExitCode::NO_ERROR,
    );

    let code = supervise(&config, &stop);
    // A CLEAN STOP MUST NOT LOOK LIKE A FAILURE. `ServiceSpecific(0)` sets the service's Win32 exit
    // code to 1066 (ERROR_SERVICE_SPECIFIC_ERROR), which the SCM counts as an error and answers with
    // the configured failure actions — the service an operator just stopped starts again by itself.
    // Only a real failure keeps the service-specific code; a zero exit is a plain `Win32(0)`.
    let exit = if code == 0 {
        ServiceExitCode::Win32(0)
    } else {
        ServiceExitCode::ServiceSpecific(code)
    };
    report(&status_handle, ServiceState::Stopped, exit);
}

/// The service's own arguments: the SCM name `--service-name` selected, and the flags
/// [`config_from_args`] accepts. The SCM starts the image with the binPath arguments, so argv[1] is
/// still `service`.
pub(super) fn service_arguments() -> Result<(String, Vec<String>), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: &[String] = if args.first().map(String::as_str) == Some("service") {
        &args[1..]
    } else {
        &args[..]
    };
    parse_service_args(rest, SERVICE_NAME)
}

pub(super) fn report(
    handle: &ServiceStatusHandle,
    state: ServiceState,
    exit_code: ServiceExitCode,
) {
    let controls = if state == ServiceState::Running {
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
    } else {
        ServiceControlAccept::empty()
    };
    let status = ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: controls,
        exit_code,
        checkpoint: 0,
        wait_hint: Duration::from_secs(0),
        process_id: None,
    };
    if let Err(error) = handle.set_service_status(status) {
        eprintln!("launch: cannot report the service status: {error}");
    }
}

/// Report a stop that is being carried out. A pending state needs a nonzero, increasing checkpoint
/// and a wait hint; zero for both is the status of a service that is not transitioning.
pub(super) fn report_pending(handle: &ServiceStatusHandle, checkpoint: u32) {
    let status = ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::StopPending,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::NO_ERROR,
        checkpoint,
        wait_hint: Duration::from_secs(15),
        process_id: None,
    };
    if let Err(error) = handle.set_service_status(status) {
        eprintln!("launch: cannot report STOP_PENDING: {error}");
    }
}

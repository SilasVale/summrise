//! The Windows half of the launcher: SCM registration, the supervisor loop, process termination and
//! the version switch (design §4.1, §4.4; fix design F1/F2/F4/F5; the 2026-11-05 versioned layout).
//!
//! Every decision this module makes is a call into the pure half in [`summrise_launch`]. What lives
//! here is only the OS effect: `windows-service` registers and reports the service, `windows-sys`
//! opens and terminates a PID after checking it is really our binary, and `std::process` owns the app
//! child. There is no PowerShell and no `sc.exe`: the SCM API is the API.
//!
//! **A versioned install boots from `current.txt`.** The supervisor resolves the app through the
//! pointer at every start; two consecutive failed starts roll the pointer back to `previous.txt`.
//! `--install-version` is the pointer transaction: verify, health-check the candidate on a scratch
//! port with a copy of the data directory, then one atomic pointer write. `--restart` adds the
//! stop/start and the health gate that prove the restarted process reports the new version;
//! `--apply` is the same plus the service restart. Nothing overwrites a version directory that
//! already exists.
//!
//! **The legacy swap runs in this process.** For a pre-versioned install (no `current.txt`), the app
//! writes `<install>/swap.request.json`; the supervisor polls it, validates the staged pair, stops
//! its own child, installs the pair, starts the child again, probes health twice, and only then
//! commits the baseline generation. A pointer-managed install refuses that request: the legacy swap
//! would install over a file the pointer never reads, so the stager must use the version layout.
//! Because the supervisor never exits to perform a switch, the SCM owns the process throughout and
//! the kill-on-close job cannot kill the updater.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::io::Write as _;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use summrise_launch::{
    app_arguments, app_exe, app_pid_file, commit_pending, commit_version, current_pointer,
    discard_pending, ensure_baseline, failure_code, generation_dir, install_pending_over_app,
    install_token, launcher_pid_file, link_to_persist, migrate_layout, now_ms, parse_config,
    parse_service_args, prepare_version, probe_candidate, read_current_pointer, read_swap_request,
    resolve_baseline, restore_current_app, restore_from_previous_at_startup, same_image,
    service_launch_arguments, sha256_bytes, split_console_args, stage_pending, staged_exe,
    staged_sidecar, swap_request, swap_result, token_action, token_text, validate_install_version,
    validate_staged_update, validate_version_name, verify_or_restore_at_startup, wait_healthy,
    write_console_link, write_swap_result, Action, AppLocation, Baseline, BaselineChoice,
    BaselineInstall, Config, ConsoleLink, Generation, Migration, MigrationHost, Pointer,
    RestartBudget, Restore, Sidecar, StagedPair, StartWatch, SwapRequestState, SwapResult,
    TokenAction, Version, VersionProbe, APP_EXE, CHILD_JOB_LIMITS, CURRENT_DIR, DEFAULT_PORT,
    LAUNCHER_EXE, LAUNCHER_PUBKEY_HEX, MAX_RESTARTS, PENDING_DIR, RELEASE_PUBKEY_HEX,
    STABLE_AFTER_MS, SWAP_REQUEST_TIMEOUT_MS, TOKEN_BYTES,
};
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, FALSE, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, TokenPrimary, TOKEN_ALL_ACCESS,
};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::RemoteDesktop::{
    WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken, WTS_CURRENT_SERVER_HANDLE,
    WTS_SESSION_INFOW,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, CreateProcessAsUserW, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};

mod cli;
mod commands;
mod process;
mod service;
mod supervise;
mod swap;

pub use cli::entry;
use cli::{config_from_args, exit_for, fail};
use commands::{apply, install_version_mode, migrate_layout_mode};
use process::{stop_console_owner, stop_owner, wait_for_pid_file, CandidateProbe};
use service::{run_console, run_service_entry, service_main, SupervisorLock};
use supervise::{spawn_app, stop_child, supervise};

/// The SCM service name. It is fixed because the installer and the operator's `--apply` both have to
/// open the same service without being told which one the other chose.
pub const SERVICE_NAME: &str = "SummriseLaunch";
const SERVICE_DISPLAY_NAME: &str = "Summrise Launcher";
const SERVICE_DESCRIPTION: &str =
    "Repairs summrise-device.exe from the baseline, supervises it, and owns the update swap.";

/// How long the launcher waits for two matching `/api/health` answers after starting a child.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a spawn waits for the port to become bindable: a Windows TIME_WAIT outlives a swap by
/// minutes, and a killed fleet is worse than a slow one.
const SPAWN_PORT_WAIT: Duration = Duration::from_secs(180);

/// How often the supervisor looks for a swap request.
const SWAP_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How long the launcher waits for the old console supervisor to exit after being terminated.
const SUPERVISOR_EXIT_TIMEOUT: Duration = Duration::from_secs(10);

/// The SCM's failure actions (fix design F5/I4): three restarts, five seconds apart, and a failure
/// counter that resets after an hour of service life.
const SERVICE_RESTART_COUNT: usize = 3;
const SERVICE_RESTART_DELAY: Duration = Duration::from_secs(5);
const SERVICE_FAILURE_RESET: Duration = Duration::from_secs(3_600);

/// `PROCESS_SYNCHRONIZE` is a process access right in the Win32 headers but windows-sys 0.52 exposes
/// the constant only for file handles. The value is fixed by the API.
const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;

// Generated by the crate: the SCM calls `ffi_service_main`, which forwards to `service_main`.
windows_service::define_windows_service!(ffi_service_main, service_main);

/// Run `schtasks` without giving it a console window and capture its answer.
///
/// The launcher is a service, so a console child would not be seen there; `summrise-launch run` is
/// also how a human exercises it, and a black window flashing for every boot is not acceptable.
fn run_schtasks(args: &[String]) -> io::Result<summrise_launch::RepairTaskToolRun> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    Ok(summrise_launch::RepairTaskToolRun {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
}

/// Ensure the installer's five-minute `SummriseRepair` task starts this install's `repair.cmd`.
///
/// The measured failure this closes: the 9VH carried `Command=C:\Program` +
/// `Arguments=Files\Summrise\repair.cmd` from the 0.3.279 installer, ran `0x80070002` every five
/// minutes, and no channel update touched it because the installer is what writes the task. The
/// action is re-registered only when it is not the quoted script; a task that is merely disabled is
/// left alone, because disabling it is the documented way to keep a machine down on purpose.
fn ensure_repair_task(config: &Config) {
    use summrise_launch::RepairTaskOutcome;
    match summrise_launch::ensure_repair_task(&config.install, run_schtasks) {
        RepairTaskOutcome::Registered { stale: true } => eprintln!(
            "launch: re-registered the SummriseRepair task: its action was not the quoted repair.cmd"
        ),
        RepairTaskOutcome::Registered { stale: false } => {
            eprintln!("launch: registered the missing SummriseRepair task")
        }
        RepairTaskOutcome::Failed(reason) => eprintln!(
            "launch: warning: could not ensure the SummriseRepair task: {reason}"
        ),
        RepairTaskOutcome::Current | RepairTaskOutcome::NoScript => {}
    }
}

/// The kill-on-close job that owns the supervised app child.
///
/// Despite the name, the job holds **only the app process**, never a process the app starts:
/// [`CHILD_JOB_LIMITS`] adds `SILENT_BREAKAWAY_OK`, so a `runs.exec` command and an installer run
/// through the device outlive the service stop that replaces its images. That is not a detail: the
/// installer stops this service to replace `summrise-launch.exe`, and if its own process were in
/// the job the stop would kill it before it could start the service again (measured 2026-11-06 on
/// DESKTOP-9VH92BJ). The app itself is still assigned explicitly, so closing this handle (which
/// process exit does implicitly) terminates it **when the assignment succeeded**: if
/// `AssignProcessToJobObject` fails, the supervisor logs a warning and continues, so that guarantee
/// is lost and a dead supervisor could leave the app behind. The supervisor performs a swap itself
/// and never exits while one is in flight (fix design F1), so there is no updater inside the job
/// that a stop could kill; `--apply` is an operator process started outside it. The handle lives
/// for the supervisor's whole lifetime and is deliberately not closed by hand.
struct ChildJob(HANDLE);

impl ChildJob {
    fn create() -> Option<ChildJob> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        };

        // SAFETY: CreateJobObjectW takes no pointers and its handle is checked; the zeroed limits
        // struct is plain-old-data, and the pointer/size pair handed to SetInformationJobObject is
        // exactly that struct with its matching information class; the handle is closed on the
        // failure path and, on success, owned by `ChildJob` (closed once in its Drop).
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle == 0 {
                eprintln!(
                    "launch: warning: CreateJobObject failed ({}); a killed supervisor could orphan the app",
                    io::Error::last_os_error()
                );
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = CHILD_JOB_LIMITS;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                eprintln!(
                    "launch: warning: SetInformationJobObject failed ({}); a killed supervisor could orphan the app",
                    io::Error::last_os_error()
                );
                CloseHandle(handle);
                return None;
            }
            Some(ChildJob(handle))
        }
    }

    fn assign(&self, child: &Child) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

        // SAFETY: both handles are live for the duration of the call - `self.0` is owned by
        // `self`, and `child.as_raw_handle()` is borrowed from `child` and not closed here - and
        // the call transfers neither ownership.
        let assigned = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
        if assigned == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the job handle this struct owns; Drop runs once, so it is closed
        // exactly once and never used afterwards.
        unsafe { CloseHandle(self.0) };
    }
}

fn open_installed_service(access: ServiceAccess) -> Result<Option<Service>, String> {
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

fn stop_service(service: &Service) -> Result<(), String> {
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

fn start_service(service: &Service) -> Result<(), String> {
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

fn wait_for_service_state(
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

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// Install / uninstall
// ─────────────────────────────────────────────────────────────────────────────────────────────────

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The install token (review I9)
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// Harden `<data>` so every file written under it inherits a safe DACL.
///
/// On Windows a file's protection is its parent's inheritable ACEs unless someone replaces the child's
/// DACL. The install token, `identity.key` and `console-token.json` are all credentials written under
/// `<data>`, so the directory itself is protected with inheritable SYSTEM/Administrators ACEs before
/// any of them is created (review C1). The read-back inside `protect_dir` is what makes a failure
/// here a refusal rather than a warning.
fn protect_data_dir(data: &Path) -> Result<(), String> {
    fs::create_dir_all(data).map_err(|error| {
        format!(
            "cannot create the data directory {}: {error}",
            data.display()
        )
    })?;
    summrise_winsec::protect_dir(data).map_err(|error| {
        format!(
            "cannot protect the data directory {} ({error}); refusing to install under an \
             unprotected directory",
            data.display()
        )
    })
}

/// Mint `<data>/token` once and protect it, or leave an existing token exactly alone.
///
/// The file is the root of the `Owner` subject. It is 32 CSPRNG bytes as 64 lower-hex characters and
/// a newline, created with `create_new` so two concurrent installers cannot both mint, and its DACL
/// is replaced with a protected one that grants full control only to SYSTEM and Administrators. If
/// anything after creation fails the file is removed, because an install that leaves an unprotected
/// token behind fails the security model rather than papering over it.
///
/// `<data>` is hardened even when the token already exists: the installer is the one place that runs
/// on every install and upgrade, and the files enrollment writes later must inherit a safe DACL.
fn ensure_install_token(data: &Path) -> Result<bool, String> {
    let path = install_token(data);
    protect_data_dir(data)?;
    match token_action(path.exists()) {
        TokenAction::Keep => Ok(false),
        TokenAction::Create => {
            let mut bytes = [0u8; TOKEN_BYTES];
            random_token_bytes(&mut bytes)?;
            let text = token_text(&bytes);
            let mut file = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => file,
                // Another installer won the race between `exists` and `create_new`: its token is
                // the install token, and the contract is to leave an existing token alone.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
                Err(error) => {
                    return Err(format!("cannot create {}: {error}", path.display()));
                }
            };
            // Protect the empty file before the secret is written, so a crash can at worst leave an
            // empty protected token (a fail-closed 401), never readable key material under the
            // directory's inherited DACL.
            if let Err(error) = summrise_winsec::protect_file(&path) {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(format!(
                    "cannot protect {} ({error}); refusing to install an unprotected token",
                    path.display()
                ));
            }
            if let Err(error) = file
                .write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
            {
                let _ = fs::remove_file(&path);
                return Err(format!("cannot write {}: {error}", path.display()));
            }
            drop(file);
            Ok(true)
        }
    }
}

/// 32 bytes from the OS CSPRNG. `BCryptGenRandom` with the system-preferred RNG needs no algorithm
/// handle and is the documented Win32 primitive for this.
fn random_token_bytes(bytes: &mut [u8; TOKEN_BYTES]) -> Result<(), String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };

    // SAFETY: with BCRYPT_USE_SYSTEM_PREFERRED_RNG the algorithm handle must be NULL (documented),
    // and `bytes` is a live 32-byte array whose pointer and length match.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(format!(
            "BCryptGenRandom failed (NTSTATUS 0x{status:08x}); refusing to mint a weak token"
        ))
    }
}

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
fn set_failure_actions(service: &Service) -> Result<(), String> {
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

fn service_info(config: &Config, exe: &Path) -> ServiceInfo {
    ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.to_path_buf(),
        // C3: one spelling of the service's argv, shared with the tests. `--data` is also where the
        // app looks for `console.json`, so the console link and the service cannot name two
        // directories.
        launch_arguments: service_launch_arguments(&config.install, &config.data, config.port),
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    }
}

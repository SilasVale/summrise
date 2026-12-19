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
    app_arguments, app_exe, app_pid_file, baseline_sidecar, commit_pending, commit_version,
    current_pointer, discard_pending, ensure_baseline, ensure_layout_marker, failure_code,
    generation_dir, install_pending_over_app, install_token, launcher_pid_file, link_to_persist,
    load_sidecar, migrate_data_dir, migrate_layout, now_ms, parse_config, parse_service_args,
    prepare_version, probe_candidate, read_current_pointer, read_swap_request, resolve_baseline,
    restore_current_app, restore_from_previous_at_startup, same_image, service_launch_arguments,
    sha256_bytes, split_console_args, stage_pending, staged_exe, staged_sidecar, swap_request,
    swap_result, token_action, token_text, validate_install_version, validate_staged_update,
    validate_version_name, verify_or_restore_at_startup, wait_healthy, write_console_link,
    write_swap_result, Action, AppLocation, Baseline, BaselineChoice, BaselineInstall, Config,
    ConsoleLink, DataMigration, DataMigrationHost, DataMigrationOutcome, Generation, Migration,
    MigrationHost, Pointer, RestartBudget, Restore, Sidecar, StagedPair, StartWatch,
    SwapRequestState, SwapResult, TokenAction, Version, VersionProbe, APP_EXE, CHILD_JOB_LIMITS,
    CURRENT_DIR, DEFAULT_PORT, LAUNCHER_EXE, LAUNCHER_PUBKEY_HEX, MAX_RESTARTS, PENDING_DIR,
    RELEASE_PUBKEY_HEX, STABLE_AFTER_MS, SWAP_REQUEST_TIMEOUT_MS, TOKEN_BYTES,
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
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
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

mod child_job;
mod cli;
mod commands;
mod control;
mod data;
mod install;
mod process;
mod repair;
mod service;
mod supervise;
mod swap;

use child_job::ChildJob;
pub use cli::entry;
use cli::{config_from_args, exit_for, fail, persist_console_link};
use commands::{apply, install_version_mode, migrate_layout_mode};
use control::{open_installed_service, start_service, stop_service};
use data::ensure_install_token;
use install::{install, uninstall};
use process::{stop_console_owner, stop_owner, wait_for_pid_file, CandidateProbe};
use repair::ensure_repair_task;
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

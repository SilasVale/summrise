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
    WTSActive, WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken, WTS_CURRENT_SERVER_HANDLE,
    WTS_SESSION_INFOW,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, CreateProcessAsUserW, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};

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

/// Parse argv and dispatch one of the launcher's modes.
pub fn entry() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(mode) = args.first().map(String::as_str) else {
        return usage();
    };

    match mode {
        "--self-check" => self_check(&args[1..]),
        "run" => match config_with_console(&args[1..]) {
            Ok((config, console)) => match persist_console_link(&config, console.as_ref()) {
                Ok(()) => run_console(&config),
                Err(error) => fail(&error),
            },
            Err(error) => fail(&error),
        },
        "service" => match parse_service_args(&args[1..], SERVICE_NAME) {
            Ok((name, _)) => run_service_entry(&name),
            Err(error) => fail(&error),
        },
        "--apply" => {
            let (Some(staged), Some(sidecar)) = (args.get(1), args.get(2)) else {
                eprintln!("launch: --apply needs <staged> <sidecar>");
                return usage();
            };
            let staged = absolute(Path::new(staged));
            let sidecar = absolute(Path::new(sidecar));
            match config_from_args(&args[3..]) {
                Ok(config) => apply(&config, &staged, &sidecar),
                Err(error) => fail(&error),
            }
        }
        "--install-version" => {
            let (Some(dir), Some(sidecar)) = (args.get(1), args.get(2)) else {
                eprintln!("launch: --install-version needs <version-dir> <sidecar>");
                return usage();
            };
            let dir = absolute(Path::new(dir));
            let sidecar = absolute(Path::new(sidecar));
            match parse_install_version_args(&args[3..]) {
                Ok((config, restart)) => install_version_mode(&config, &dir, &sidecar, restart),
                Err(error) => fail(&error),
            }
        }
        "--migrate-layout" => match parse_migrate_args(&args[1..]) {
            Ok((config, sidecar)) => migrate_layout_mode(&config, sidecar.as_deref()),
            Err(error) => fail(&error),
        },
        "--start-shell" => match parse_start_shell_args(&args[1..]) {
            Ok(install) => start_shell(&install),
            Err(error) => fail(&error),
        },
        "--install-service" => match parse_install_args(&args[1..]) {
            Ok((config, seed_sidecar, console, replace)) => {
                match persist_console_link(&config, console.as_ref()) {
                    Ok(()) => exit_for(install(&config, seed_sidecar.as_deref(), replace)),
                    Err(error) => fail(&error),
                }
            }
            Err(error) => fail(&error),
        },
        "--uninstall-service" => exit_for(uninstall()),
        "-h" | "--help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("launch: unknown mode {other:?}");
            usage()
        }
    }
}

/// `--self-check <install> [--data <data>]`: what the launcher can prove about this install.
///
/// Read-only and safe to run while the service runs: it opens files and hashes them, and nothing
/// else. Exit 0 when every check passes, 1 when one does not — an operator's script can branch on
/// that without parsing English.
fn self_check(args: &[String]) -> ExitCode {
    let mut install: Option<PathBuf> = None;
    let mut data: Option<PathBuf> = None;
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--install" => match arguments.next() {
                Some(value) => install = Some(PathBuf::from(value)),
                None => return self_check_usage(),
            },
            "--data" => match arguments.next() {
                Some(value) => data = Some(PathBuf::from(value)),
                None => return self_check_usage(),
            },
            other if other.starts_with("--") => return self_check_usage(),
            other => {
                if install.is_none() {
                    install = Some(PathBuf::from(other));
                } else {
                    return self_check_usage();
                }
            }
        }
    }
    let Some(install) = install else {
        return self_check_usage();
    };
    let install = absolute(&install);
    let report = summrise_launch::inspect(&install, data.as_deref());
    println!("summrise-launch self-check: {}", install.display());
    print!("{report}");
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn self_check_usage() -> ExitCode {
    eprintln!("launch: --self-check needs <install> [--data <data>]");
    ExitCode::from(2)
}

fn usage() -> ExitCode {
    print_usage();
    ExitCode::from(2)
}

fn print_usage() {
    eprintln!(
        "\
summrise-launch — repair, supervise and swap summrise-device.exe

  summrise-launch run [--install DIR] [--data DIR] [--port N]
                      [--files-shared-root PATH]
                      [--console-url URL --console-token-file PATH]
                      [--mesh-broker ORIGIN [--mesh-relay ADDR] [--mesh-stun ADDR]
                       [--mesh-broker-pin HEX [--mesh-broker-pin-next HEX]]
                       [--mesh-broker-allow-insecure]]
  summrise-launch service [--service-name NAME]
  summrise-launch --install-version <version-dir> <sidecar> [--restart]
                      [--install DIR] [--data DIR] [--port N]
  summrise-launch --apply <staged> <sidecar> [--install DIR] [--data DIR] [--port N]
                      [--files-shared-root PATH]
  summrise-launch --migrate-layout [--install DIR] [--data DIR] [--port N]
                      [--sidecar <signed sidecar>]
  summrise-launch --start-shell [--install <dir>]
  summrise-launch --install-service [--replace-baseline] [--seed-sidecar <path>]
                      [--install DIR] [--data DIR] [--port N]
                      [--files-shared-root PATH]
                      [--console-url URL --console-token-file PATH]
                      [--mesh-broker ORIGIN [--mesh-relay ADDR] [--mesh-stun ADDR]
                       [--mesh-broker-pin HEX [--mesh-broker-pin-next HEX]]
                       [--mesh-broker-allow-insecure]]
  summrise-launch --uninstall-service

The port defaults to SUMMRISE_PORT, then {}. The install directory defaults to the
launcher's own directory, and the data directory to <install>/data. The service name defaults to
SummriseLaunch; a service registered under another name must pass that name to `service`.

--files-shared-root, --console-url/--console-token-file and
--mesh-broker/--mesh-relay/--mesh-stun and the three broker pin flags are persisted as
<data>/console.json for the app to read; the service argv carries none of them. A broker must be
an http:// or https:// host:port origin, a relay or STUN reflector must be host:port, and either
without a broker is refused. An https broker needs --mesh-broker-pin (64 hex); a pin needs an
https broker; --mesh-broker-allow-insecure permits plaintext to a non-local broker. Running
without these flags leaves an existing link in place; remove the file to disarm it.

--install-service seeds <install>/baseline/current when the tree has no baseline: it migrates the
pre-generation flat pair (baseline/summrise-device.exe + baseline/summrise-device.json), or copies
the install's summrise-device.exe with the signed sidecar named by --seed-sidecar. With neither, the
install fails and no service is registered. An existing complete current generation is left alone.

The product never runs --apply: the app writes <install>/swap.request.json and the running
supervisor performs the swap, writing <install>/swap.result.json. --apply is an operator-only manual
entry point that runs the same transaction once while no supervisor is serving. There is one
supervisor per install: a named mutex makes a second `run` (or a `run` beside the service) exit
rather than race the swap transaction.

--install-version verifies versions/<name>/summrise-device.exe against the signed sidecar, starts it
on a scratch port with a copy of the data directory, requires two matching /api/health answers, and
only then writes <install>/current.txt (a temporary file renamed over it) naming the directory. The
version that was current is recorded in previous.txt and its directory is left on disk; any failure
before the pointer write leaves current.txt untouched. --restart additionally stops and starts the
install's owner (the SCM service, else the console child) and requires the restarted process to
report the version current.txt names; a restart or health failure exits non-zero and leaves
current.txt/previous.txt as the commit wrote them, so the operator can still roll back. --apply runs
the same steps and then restarts the service (or, with no service, leaves a manual child running from
the new pointer). A pre-versioned install has no current.txt and keeps running the flat app from
baseline/current; two failed starts of a versioned install's current version roll current.txt back to
previous.txt.

--migrate-layout is the installer's one-time move from a flat install to versions/<name>/: it copies
the flat app and a trusted sidecar (--sidecar when given, else baseline/current) into a version
directory through a temporary directory and renames it into place, writes current.txt, and restarts
the service (or the console child) requiring two matching /api/health answers. An existing version
directory with different bytes is refused, never overwritten. A failure removes current.txt again
and restarts the flat layout; an existing current.txt makes the mode a successful no-op. It never
writes previous.txt and never removes the flat exe or the baseline.

The supervisor starts the app with --install, --data, --port, --token-file and the release facts of
the sidecar it booted: --release-version, --release-sha and --release-channel (stable or canary).
The app records those in state.json and /api/health; there is no other source for its version or
channel. The child is also marked SUMMRISE_SUPERVISED=1: only a process with a supervisor may exit
after a panel enrollment and trust that it will be brought back."
    ,
        DEFAULT_PORT
    );
}

fn fail(error: &str) -> ExitCode {
    eprintln!("launch: {error}");
    ExitCode::from(2)
}

fn exit_for(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("launch: {error}");
            ExitCode::from(1)
        }
    }
}

fn config_from_args(args: &[String]) -> Result<Config, String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot resolve the launcher's own path: {error}"))?;
    let default_install = exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let env_port = std::env::var("SUMMRISE_PORT").ok();
    let config = parse_config(args, &default_install, env_port.as_deref())?;
    Ok(Config {
        install: absolute(&config.install),
        data: absolute(&config.data),
        port: config.port,
    })
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `--migrate-layout`'s arguments: the usual install/data/port plus an optional signed sidecar.
///
/// `--sidecar` is split out before [`parse_config`], which refuses flags it does not own. It is a
/// migration-only input: the version directory's sidecar is the one written into the install.
fn parse_migrate_args(args: &[String]) -> Result<(Config, Option<PathBuf>), String> {
    let mut sidecar: Option<PathBuf> = None;
    let mut config_args: Vec<String> = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--sidecar" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--sidecar needs a value".to_string())?;
            if sidecar.is_some() {
                return Err("--sidecar was given more than once".to_string());
            }
            sidecar = Some(absolute(Path::new(value)));
            index += 2;
        } else {
            config_args.push(args[index].clone());
            index += 1;
        }
    }
    let config = config_from_args(&config_args)?;
    Ok((config, sidecar))
}

/// `--install-version`'s arguments: the usual install/data/port plus the optional `--restart`.
///
/// `--restart` is split out before [`parse_config`], which refuses flags it does not own. It is a
/// boolean: without it `--install-version` stays the pointer-only transaction the device's updater
/// uses, and with it the launcher also stops/starts the owner and requires the new version to
/// answer. [`install_version_mode`] owns the two effects.
fn parse_install_version_args(args: &[String]) -> Result<(Config, bool), String> {
    let mut restart = false;
    let mut config_args: Vec<String> = Vec::with_capacity(args.len());
    for arg in args {
        if arg == "--restart" {
            if restart {
                return Err("--restart was given more than once".to_string());
            }
            restart = true;
        } else {
            config_args.push(arg.clone());
        }
    }
    Ok((config_from_args(&config_args)?, restart))
}

/// Parse `--install-service`'s arguments: the installer's normal flags, `--seed-sidecar <path>`, and
/// the remote link flags (console and mesh).
///
/// The seed sidecar is not a launcher flag — `parse_config` would refuse it, and a supervisor must
/// never accept a sidecar from argv, so it is removed here and passed to the installer only (NEW-1).
/// The remote flags are removed for the same reason and persisted as `<data>/console.json` (C3):
/// the service's argv carries no remote fact, and its environment is not settable from here.
/// Parse `--start-shell`: where the shell binary lives. The installer passes `--install`; a human can
/// run it from the install directory and let the parent of this executable be the default.
fn parse_start_shell_args(args: &[String]) -> Result<PathBuf, String> {
    let mut install = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--install" => {
                let value = args
                    .get(index + 1)
                    .ok_or("--start-shell: --install needs <dir>")?;
                install = Some(absolute(Path::new(value)));
                index += 2;
            }
            other => return Err(format!("--start-shell: unknown argument '{other}'")),
        }
    }
    let install = install
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
        })
        .ok_or("--start-shell: cannot find the install directory")?;
    if summrise_launch::shell_executable(&install).is_none() {
        return Err(format!(
            "--start-shell: no desktop\\SummriseDesktop.exe or summrise-shell.exe in {}",
            install.display()
        ));
    }
    Ok(install)
}

/// Start the tray in every signed-in user session: the console desktop, a connected RDP session,
/// and a disconnected RDP session whose user is still signed in.
///
/// The installer runs elevated, not as SYSTEM; `WTSQueryUserToken` needs SeTcb, so the installer calls
/// this through a one-shot SYSTEM task rather than relying on its own token. The shell is started
/// with the *user's* primary token, environment block and `winsta0\default`, which is what makes the
/// WebView2 profile land in LocalAppData and the capture thread see the input desktop.
fn start_shell(install: &Path) -> ExitCode {
    match start_shell_in_active_sessions(install) {
        Ok(0) => {
            eprintln!("start-shell: no signed-in user session; the login Run entry will start it");
            ExitCode::SUCCESS
        }
        Ok(count) => {
            println!("start-shell: started the shell in {count} signed-in session(s)");
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error),
    }
}

fn start_shell_in_active_sessions(install: &Path) -> Result<usize, String> {
    // SAFETY: the session buffer is freed once, after the slice is no longer used; every token and
    // process handle is closed on every path.
    unsafe {
        let mut sessions: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
        let mut count = 0u32;
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count) == 0 {
            return Err(format!(
                "cannot enumerate the machine's sessions: {}",
                io::Error::last_os_error()
            ));
        }
        let slice = if sessions.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(sessions, count as usize)
        };
        let mut started = 0usize;
        let mut last_error = None;
        for session in slice {
            if !summrise_launch::session_can_start_shell(session.State as u32) {
                continue;
            }
            let mut user_token: HANDLE = 0;
            if WTSQueryUserToken(session.SessionId, &mut user_token) == 0 {
                // A console session at the sign-in screen is active but has no user token; that is
                // not a failure to start a shell, it is a session with nobody to start it for.
                continue;
            }
            let outcome = start_shell_with_token(install, user_token);
            CloseHandle(user_token);
            match outcome {
                Ok(()) => started += 1,
                Err(error) => last_error = Some(error),
            }
        }
        WTSFreeMemory(sessions.cast());
        if started == 0 {
            if let Some(error) = last_error {
                return Err(error);
            }
        }
        Ok(started)
    }
}

unsafe fn start_shell_with_token(install: &Path, user_token: HANDLE) -> Result<(), String> {
    let mut primary: HANDLE = 0;
    if DuplicateTokenEx(
        user_token,
        TOKEN_ALL_ACCESS,
        std::ptr::null(),
        SecurityImpersonation,
        TokenPrimary,
        &mut primary,
    ) == 0
    {
        return Err(format!(
            "cannot duplicate the user's token: {}",
            io::Error::last_os_error()
        ));
    }

    let mut environment: *mut std::ffi::c_void = std::ptr::null_mut();
    let has_environment = CreateEnvironmentBlock(&mut environment, primary, FALSE) != 0;

    let mut desktop: Vec<u16> = OsStr::new("winsta0\\default")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let exe = summrise_launch::shell_executable(install).ok_or_else(|| {
        format!(
            "no desktop\\SummriseDesktop.exe or summrise-shell.exe in {}",
            install.display()
        )
    })?;
    let mut command: Vec<u16> = format!("\"{}\"", exe.display())
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let current: Vec<u16> = install.as_os_str().encode_wide().chain(Some(0)).collect();

    let mut startup: STARTUPINFOW = std::mem::zeroed();
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    startup.lpDesktop = desktop.as_mut_ptr();
    let mut process: PROCESS_INFORMATION = std::mem::zeroed();
    let started = CreateProcessAsUserW(
        primary,
        std::ptr::null(),
        command.as_mut_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        FALSE,
        CREATE_UNICODE_ENVIRONMENT,
        if has_environment {
            environment
        } else {
            std::ptr::null()
        },
        current.as_ptr(),
        &startup,
        &mut process,
    );
    let error = io::Error::last_os_error();

    if has_environment {
        DestroyEnvironmentBlock(environment);
    }
    if started != 0 {
        CloseHandle(process.hProcess);
        CloseHandle(process.hThread);
    }
    CloseHandle(primary);

    if started == 0 {
        return Err(format!(
            "cannot start the local shell in the user session: {error}"
        ));
    }
    Ok(())
}

fn parse_install_args(
    args: &[String],
) -> Result<(Config, Option<PathBuf>, Option<ConsoleLink>, bool), String> {
    let mut launcher_args = Vec::with_capacity(args.len());
    let mut seed_sidecar = None;
    let mut replace = false;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--replace-baseline" {
            replace = true;
            index += 1;
        } else if args[index] == "--seed-sidecar" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--seed-sidecar needs a path".to_string())?;
            seed_sidecar = Some(absolute(Path::new(value)));
            index += 2;
        } else {
            launcher_args.push(args[index].clone());
            index += 1;
        }
    }
    let (launcher_args, console) = split_console_args(&launcher_args)?;
    let config = config_from_args(&launcher_args)?;
    Ok((config, seed_sidecar, console, replace))
}

/// Parse a `run` argv: the supervisor's flags plus the remote link, which is persisted not
/// forwarded (the child reads `<data>/console.json`).
fn config_with_console(args: &[String]) -> Result<(Config, Option<ConsoleLink>), String> {
    let (launcher_args, console) = split_console_args(args)?;
    Ok((config_from_args(&launcher_args)?, console))
}

/// Persist the remote link when the operator supplied one; leave an existing link alone otherwise.
///
/// An install without the flags does not erase a link a previous install wrote: the operator's only
/// instruction to disarm is to remove the file, and an idempotent `--install-service` must not turn
/// a working console or mesh channel off by being re-run.
fn persist_console_link(config: &Config, console: Option<&ConsoleLink>) -> Result<(), String> {
    match console {
        Some(link) => {
            // The app resolves the token path from its own working directory (the install root),
            // not the operator's shell; persisting an absolute path is the only stable spelling.
            // `link_to_persist` also carries a previously installed `mesh_stun` forward when this
            // rewrite names the mesh without naming a reflector.
            let link = link_to_persist(&config.data, link)?;
            write_console_link(&config.data, &link)?;
            Ok(())
        }
        None => Ok(()),
    }
}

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
struct SupervisorLock(HANDLE);

impl SupervisorLock {
    fn acquire(install: &Path) -> Result<SupervisorLock, String> {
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

fn service_main(_arguments: Vec<OsString>) {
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
fn service_arguments() -> Result<(String, Vec<String>), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: &[String] = if args.first().map(String::as_str) == Some("service") {
        &args[1..]
    } else {
        &args[..]
    };
    parse_service_args(rest, SERVICE_NAME)
}

fn report(handle: &ServiceStatusHandle, state: ServiceState, exit_code: ServiceExitCode) {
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
fn report_pending(handle: &ServiceStatusHandle, checkpoint: u32) {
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

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The supervisor loop
// ─────────────────────────────────────────────────────────────────────────────────────────────────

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

fn spawn_app(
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
fn stop_child(child: &mut Option<Child>) -> Result<(), String> {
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

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The swap
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// What one poll of the request file did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwapPoll {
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
fn poll_swap(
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
fn install_version_mode(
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
fn migrate_layout_mode(config: &Config, sidecar: Option<&Path>) -> ExitCode {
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

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The candidate's health check (2026-11-05 design, step 3)
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// The version probe `--install-version` and `--apply` use.
///
/// The probe itself (copy, scratch port, two health answers) lives in the launcher core so it can be
/// tested on Linux; this host supplies the one effect the core cannot: starting and stopping the
/// real candidate process.
#[derive(Default)]
struct CandidateProbe {
    child: RefCell<Option<Child>>,
}

impl summrise_launch::CandidateHost for CandidateProbe {
    fn start(&self, config: &Config, version: &Version) -> Result<u32, String> {
        let child = spawn_app(config, &version.exe, &version.sidecar, false)
            .map_err(|error| format!("cannot start version {}: {error}", version.name))?;
        let pid = child.id();
        *self.child.borrow_mut() = Some(child);
        Ok(pid)
    }

    fn stop(&self, _config: &Config, _pid: u32) {
        if let Some(mut child) = self.child.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl VersionProbe for CandidateProbe {
    fn probe(&self, config: &Config, version: &Version) -> Result<(), String> {
        probe_candidate(config, version, self)
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// Stopping the previous owner
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// Stop the current app: through the SCM when the service is installed, otherwise through the pid
/// files the console supervisor writes.
fn stop_owner(config: &Config, service: &Option<Service>) -> Result<(), String> {
    match service {
        Some(service) => stop_service(service),
        None => stop_console_owner(config),
    }
}

/// Stop a console supervisor and its child.
///
/// The supervisor is stopped first: it owns the child through a kill-on-close job, so terminating
/// the supervisor is what takes the child with it. Killing the child first would only invite the
/// supervisor to restart it before the manual swap began.
fn stop_console_owner(config: &Config) -> Result<(), String> {
    let launcher_pid = read_pid(&launcher_pid_file(&config.data));
    if let Some(pid) = launcher_pid {
        if process_name(pid).is_some_and(|name| name.eq_ignore_ascii_case(LAUNCHER_EXE)) {
            let mut launcher_paths = vec![config.install.join(LAUNCHER_EXE)];
            if let Ok(current) = std::env::current_exe() {
                launcher_paths.push(current);
            }
            terminate_verified(pid, &launcher_paths)?;
            wait_for_process_exit(pid, &launcher_paths, SUPERVISOR_EXIT_TIMEOUT)?;
        }
    }
    let app_pid = read_pid(&app_pid_file(&config.data));
    if let Some(pid) = app_pid {
        if process_name(pid).is_some_and(|name| name.eq_ignore_ascii_case(APP_EXE)) {
            terminate_verified(pid, &[app_exe(&config.install)])?;
        }
    }
    let _ = fs::remove_file(app_pid_file(&config.data));
    let _ = fs::remove_file(launcher_pid_file(&config.data));
    wait_for_port_free(config.port, Duration::from_secs(10))
}

fn wait_for_port_free(port: u16, timeout: Duration) -> Result<(), String> {
    // Bind-based, not connect-based: see `summrise_launch::wait_for_bindable_port`.
    summrise_launch::wait_for_bindable_port(port, timeout)
}

fn wait_for_pid_file(path: &Path, timeout: Duration) -> Option<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(pid) = read_pid(path) {
            return Some(pid);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn open_process(access: u32, pid: u32) -> Option<HANDLE> {
    // SAFETY: no pointers are passed; the call only opens a process handle, which is either valid
    // or 0, and the caller takes ownership of a non-zero one.
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle == 0 {
        None
    } else {
        Some(handle)
    }
}

fn image_path(handle: HANDLE) -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `handle` is a live process handle with query access (from `open_process`), `buffer`
    // is 1024 u16 elements, and `length` starts as that capacity in UTF-16 units.
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length) };
    if ok == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(
        &buffer[..length as usize],
    )))
}

fn process_name(pid: u32) -> Option<String> {
    let handle = open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid)?;
    let name = image_path(handle).and_then(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    });
    // SAFETY: `handle` came from `open_process` and is closed exactly once here, after its last
    // use; `image_path` only borrowed it.
    unsafe { CloseHandle(handle) };
    name
}

/// Terminate `pid` only if its image path is one of `expected`. A recycled PID must never cost the
/// device an unrelated process — including the same executable name from another install.
fn terminate_verified(pid: u32, expected: &[PathBuf]) -> Result<(), String> {
    let Some(handle) = open_process(
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
        pid,
    ) else {
        return Ok(()); // already gone
    };
    let actual = image_path(handle);
    let is_ours = actual
        .as_deref()
        .is_some_and(|actual| expected.iter().any(|wanted| same_image(actual, wanted)));
    if !is_ours {
        // SAFETY: `handle` is still owned here and is closed exactly once on this early-return
        // path; nothing uses it afterwards.
        unsafe { CloseHandle(handle) };
        return Err(format!(
            "pid {pid} is not {} (found {}); refusing to stop it",
            expected
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(" or "),
            actual
                .as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "<unreadable>".to_owned())
        ));
    }
    // SAFETY: `handle` is a live process handle opened with PROCESS_TERMINATE, and the call takes
    // no pointers.
    let terminated = unsafe { TerminateProcess(handle, 1) };
    // SAFETY: `handle` was also opened with PROCESS_SYNCHRONIZE and is still owned here; the wait
    // only reads it, and CloseHandle ends that ownership exactly once, after the last use.
    unsafe {
        WaitForSingleObject(handle, 5_000);
        CloseHandle(handle);
    }
    if terminated == 0 {
        return Err(format!(
            "TerminateProcess({pid}) failed: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn wait_for_process_exit(pid: u32, expected: &[PathBuf], timeout: Duration) -> Result<(), String> {
    let Some(handle) = open_process(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, pid)
    else {
        return Ok(());
    };
    let actual = image_path(handle);
    let is_ours = actual
        .as_deref()
        .is_some_and(|actual| expected.iter().any(|wanted| same_image(actual, wanted)));
    if !is_ours {
        // SAFETY: `handle` is still owned here and is closed exactly once on this early-return
        // path; nothing uses it afterwards.
        unsafe { CloseHandle(handle) };
        return Err(format!(
            "pid {pid} is not {} (found {}); refusing to wait on it",
            expected
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(" or "),
            actual
                .as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "<unreadable>".to_owned())
        ));
    }
    // SAFETY: `handle` was opened with PROCESS_SYNCHRONIZE and is live here; the timeout value
    // only bounds the wait.
    let waited = unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) };
    // SAFETY: `handle` is closed exactly once here, after the wait; it is not used afterwards.
    unsafe { CloseHandle(handle) };
    if waited == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(format!(
            "the process at {} (pid {pid}) did not exit within {}s; the update would race it",
            expected
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(" or "),
            timeout.as_secs()
        ))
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

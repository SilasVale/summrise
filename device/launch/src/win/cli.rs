//! The command line: `entry`, the usage text, and the argument parsing every mode shares.
//!
//! Extracted from `win.rs`: `entry` dispatches on the parsed mode, and the usage text with
//! `fail`/`exit_for` is the surface the other `win` submodules report through. The items keep the
//! reach they had in the parent through `pub(super)`.

use super::*;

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
pub(super) fn self_check(args: &[String]) -> ExitCode {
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

pub(super) fn self_check_usage() -> ExitCode {
    eprintln!("launch: --self-check needs <install> [--data <data>]");
    ExitCode::from(2)
}

pub(super) fn usage() -> ExitCode {
    print_usage();
    ExitCode::from(2)
}

pub(super) fn print_usage() {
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

pub(super) fn fail(error: &str) -> ExitCode {
    eprintln!("launch: {error}");
    ExitCode::from(2)
}

pub(super) fn exit_for(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("launch: {error}");
            ExitCode::from(1)
        }
    }
}

pub(super) fn config_from_args(args: &[String]) -> Result<Config, String> {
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

pub(super) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `--migrate-layout`'s arguments: the usual install/data/port plus an optional signed sidecar.
///
/// `--sidecar` is split out before [`parse_config`], which refuses flags it does not own. It is a
/// migration-only input: the version directory's sidecar is the one written into the install.
pub(super) fn parse_migrate_args(args: &[String]) -> Result<(Config, Option<PathBuf>), String> {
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
pub(super) fn parse_install_version_args(args: &[String]) -> Result<(Config, bool), String> {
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
pub(super) fn parse_start_shell_args(args: &[String]) -> Result<PathBuf, String> {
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
            "--start-shell: no installed shell in {} (expected desktop\\SummriseDesktop.exe or summrise-shell.exe)",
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
pub(super) fn start_shell(install: &Path) -> ExitCode {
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

pub(super) fn start_shell_in_active_sessions(install: &Path) -> Result<usize, String> {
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
            let outcome = start_shell_with_token(install, session.SessionId, user_token);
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

unsafe fn start_shell_with_token(
    install: &Path,
    session_id: u32,
    user_token: HANDLE,
) -> Result<(), String> {
    let exe = shell_exe(install)?;
    // The Electron desktop surface owns its helper: `helper-host` is the sole starter/owner when
    // `desktop\SummriseDesktop.exe` is present. The launcher only creates the desktop process and
    // does NOT spawn a helper or probe for a running one — a second starter in login/upgrade would
    // race the host's admission. The desktop app itself refuses a second owner and quits cleanly.
    let desktop_surface = exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("SummriseDesktop.exe"));
    if desktop_surface {
        let pid = create_process_in_session(user_token, &exe, install)?;
        println!(
            "start-shell: started desktop shell pid={pid} in session {session_id}; helper is owned by the Electron host"
        );
        return Ok(());
    }
    let _pid = create_process_in_session(user_token, &exe, install)?;
    // The Rust fallback carries its own helper start: the per-user helper, in the same session and
    // under the same token, is how the device's screen and visible-browser capabilities register
    // when the Electron host is not the surface. A missing payload, an already-running helper (the
    // snapshot check), or a failed spawn is logged and never fails the shell start: there is no
    // admission gate here (the Electron host's quit-on-unavailable door is the desktop's business,
    // not the launcher's), and the helper's own named lease refuses a second live owner even if the
    // snapshot raced. The helper lives in the session exactly like the shell: its parent and stdin
    // watchers end it when its owner goes away, and session teardown ends what remains; the launcher
    // keeps no handle to reclaim.
    if let Some(helper) = summrise_launch::helper_executable(install) {
        let already_running = helper_running_in_session(session_id);
        if summrise_launch::launcher_starts_helper(false, true, already_running) {
            match create_process_in_session(user_token, &helper, install) {
                Ok(pid) => {
                    println!("start-shell: started summrise-helper.exe pid={pid} in session {session_id}")
                }
                Err(error) => {
                    eprintln!("start-shell: helper not started in session {session_id}: {error}")
                }
            }
        }
    }
    Ok(())
}

fn shell_exe(install: &Path) -> Result<PathBuf, String> {
    summrise_launch::shell_executable(install)
        .ok_or_else(|| {
            format!(
                "no installed shell in {} (expected desktop\\SummriseDesktop.exe or summrise-shell.exe)",
                install.display()
            )
        })
}

/// Whether a `summrise-helper.exe` already runs in `session_id`. A snapshot that cannot be taken
/// answers `false`: spawning anyway is safe (the helper's lease refuses a second owner), and
/// refusing to spawn on a transient snapshot error would silently drop the capability.
fn helper_running_in_session(session_id: u32) -> bool {
    // SAFETY: the snapshot handle is checked against INVALID_HANDLE_VALUE and closed once, on
    // every path out; PROCESSENTRY32W is plain-old-data, zero-initialised here and given its
    // size before Process32FirstW/NextW read it, and each pid handed to ProcessIdToSessionId
    // comes straight from the snapshot row just read.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = Process32FirstW(snapshot, &mut entry);
        let mut running = false;
        while found != 0 {
            let name = String::from_utf16_lossy(&entry.szExeFile);
            let name = name.split('\0').next().unwrap_or("");
            if name.eq_ignore_ascii_case("summrise-helper.exe") {
                let mut pid_session = 0u32;
                if ProcessIdToSessionId(entry.th32ProcessID, &mut pid_session) != 0
                    && pid_session == session_id
                {
                    running = true;
                    break;
                }
            }
            found = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        running
    }
}

/// Create one process in the user's session: the user's primary token, environment block and
/// `winsta0\\default` desktop, fire-and-forget like the shell start has always been. Returns the
/// new process id; every handle taken here is closed here.
unsafe fn create_process_in_session(
    user_token: HANDLE,
    exe: &Path,
    install: &Path,
) -> Result<u32, String> {
    // SAFETY: (see the callers) `user_token` is a live impersonation token from
    // WTSQueryUserToken, closed by the caller; everything else is owned and freed in this fn.
    unsafe {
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
        let pid = process.dwProcessId;

        if has_environment {
            DestroyEnvironmentBlock(environment);
        }
        if started != 0 {
            CloseHandle(process.hProcess);
            CloseHandle(process.hThread);
        }
        CloseHandle(primary);

        if started == 0 {
            return Err(format!("cannot start {}: {error}", exe.display()));
        }
        Ok(pid)
    }
}

pub(super) fn parse_install_args(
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
pub(super) fn config_with_console(
    args: &[String],
) -> Result<(Config, Option<ConsoleLink>), String> {
    let (launcher_args, console) = split_console_args(args)?;
    Ok((config_from_args(&launcher_args)?, console))
}

/// Persist the remote link when the operator supplied one; leave an existing link alone otherwise.
///
/// An install without the flags does not erase a link a previous install wrote: the operator's only
/// instruction to disarm is to remove the file, and an idempotent `--install-service` must not turn
/// a working console or mesh channel off by being re-run.
pub(super) fn persist_console_link(
    config: &Config,
    console: Option<&ConsoleLink>,
) -> Result<(), String> {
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

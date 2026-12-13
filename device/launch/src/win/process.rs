//! Process ownership helpers: the candidate probe and verified termination.
//!
//! Extracted from `win.rs`: [`CandidateProbe`] supplies the one effect the launcher core
//! cannot (starting and stopping the real candidate process), and the stop helpers terminate
//! a pid only after checking the image at that pid is really ours. Every decision stays a
//! call into the pure half in `summrise_launch`; this module owns only the OS effect.

use super::*;

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The candidate's health check (2026-11-05 design, step 3)
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// The version probe `--install-version` and `--apply` use.
///
/// The probe itself (copy, scratch port, two health answers) lives in the launcher core so it can be
/// tested on Linux; this host supplies the one effect the core cannot: starting and stopping the
/// real candidate process.
#[derive(Default)]
pub(super) struct CandidateProbe {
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
pub(super) fn stop_owner(config: &Config, service: &Option<Service>) -> Result<(), String> {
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
pub(super) fn stop_console_owner(config: &Config) -> Result<(), String> {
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

pub(super) fn wait_for_pid_file(path: &Path, timeout: Duration) -> Option<u32> {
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

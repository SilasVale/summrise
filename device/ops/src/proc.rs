//! Processes and sessions: Toolhelp32 enumeration, `QueryFullProcessImageNameW`,
//! `NtQueryInformationProcess(ProcessCommandLineInformation)` for command lines,
//! `ProcessIdToSessionId` for sessions and token+`LookupAccountSidW` for owners.
//!
//! `proc list`, `proc kill` and `proc wait` **exclude the calling process's own PID** (the running
//! `summrise-ops.exe`), so `summrise-ops proc wait --name summrise-ops.exe --gone --install DIR`
//! waits for a firing repair tick instead of waiting for itself. `proc kill --pid <own pid>` is
//! refused (`refusing_to_kill_self`) and never terminates itself.
//!
//! `proc kill` and `proc wait --install DIR` only act on processes whose executable path is under
//! DIR (case-insensitive, separator boundary), re-checked on the live process handle before
//! termination so a reused PID cannot be killed by name match alone.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::path::Path;

use serde_json::Value;

use crate::args::path_is_under;
use crate::error::{ok, CliError, CliResult};
use crate::glob::{contains_ignore_case, glob_match};

/// The default polling interval for `proc wait`.
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 30_000;
const POLL_INTERVAL_MS: u64 = 250;

/// One process row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub name: String,
    pub pid: u32,
    pub session: Option<u32>,
    pub path: String,
    pub cmdline: String,
    pub owner: Option<String>,
}

/// Pure matching rule for `proc list`/`proc kill`: name glob (case-insensitive) AND command-line
/// substring (case-insensitive); `None` filters match all. Self-exclusion is applied by callers
/// before this predicate.
pub fn matches_filters(
    info: &ProcessInfo,
    name_pattern: Option<&str>,
    cmdline_substring: Option<&str>,
) -> bool {
    if let Some(pattern) = name_pattern {
        if !glob_match(pattern, &info.name, true) {
            return false;
        }
    }
    if let Some(needle) = cmdline_substring {
        if !contains_ignore_case(&info.cmdline, needle) {
            return false;
        }
    }
    true
}

/// Pure install-path guard for one process: empty paths are not eligible; when `install` is
/// absent every process is eligible.
pub fn eligible_for_install(path: &str, install: Option<&Path>) -> bool {
    match install {
        None => true,
        Some(install) => {
            if path.is_empty() {
                false
            } else {
                path_is_under(path, &install.to_string_lossy())
            }
        }
    }
}

/// `proc list [--name PATTERN] [--cmdline SUBSTR] [--session] [--owner]`.
pub fn list(
    name: Option<&str>,
    cmdline: Option<&str>,
    _with_session: bool,
    with_owner: bool,
) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::list(name, cmdline, with_owner)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, cmdline, _with_session, with_owner);
        Err(CliError::unsupported("proc list"))
    }
}

/// `proc kill (--pid N | --name PATTERN [--cmdline SUBSTR]) [--install DIR]`.
pub fn kill(
    pid: Option<u32>,
    name: Option<&str>,
    cmdline: Option<&str>,
    install: Option<&Path>,
) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::kill(pid, name, cmdline, install)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, name, cmdline, install);
        Err(CliError::unsupported("proc kill"))
    }
}

/// `proc wait --name PATTERN --gone [--install DIR] [--timeout-ms N]`.
pub fn wait_gone(name: &str, install: Option<&Path>, timeout_ms: u64) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::wait_gone(name, install, timeout_ms)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, install, timeout_ms);
        Err(CliError::unsupported("proc wait"))
    }
}

/// `session user`: the first `explorer.exe`'s session and owner (`DOMAIN\user`).
pub fn session_user() -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::session_user()
    }
    #[cfg(not(windows))]
    {
        Err(CliError::unsupported("session user"))
    }
}

/// Full process list for `inspect` (path/cmdline/session, no owner), excluding the caller.
pub fn processes() -> CliResult<Vec<ProcessInfo>> {
    #[cfg(windows)]
    {
        windows_impl::processes(false)
    }
    #[cfg(not(windows))]
    {
        Err(CliError::unsupported("proc list"))
    }
}

/// The `proc list` document shape.
pub fn list_document(processes: &[ProcessInfo]) -> Value {
    let rows: Vec<Value> = processes
        .iter()
        .map(|process| {
            let mut row = serde_json::Map::new();
            row.insert("name".into(), serde_json::json!(process.name));
            row.insert("pid".into(), serde_json::json!(process.pid));
            row.insert("session".into(), serde_json::json!(process.session));
            row.insert("path".into(), serde_json::json!(process.path));
            row.insert("cmdline".into(), serde_json::json!(process.cmdline));
            if let Some(owner) = &process.owner {
                row.insert("owner".into(), serde_json::json!(owner));
            }
            Value::Object(row)
        })
        .collect();
    ok(serde_json::json!({ "processes": rows }))
}

/// Decode the `length` UTF-16 code units Windows wrote into `buffer`.
///
/// `LookupAccountSidW` and the WTS string queries report the number of characters written
/// **excluding** the terminating NUL on success, so the count is used as-is, clamped to the
/// allocation. Subtracting one here dropped the last character of every account name
/// (`DESKTOP-9VH92BJ\13122` came back as `DESKTOP-9VH92B\1312`).
fn utf16_prefix(buffer: &[u16], length: u32) -> String {
    String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())])
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::time::{Duration, Instant};

    use serde_json::json;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, LookupAccountSidW, TokenUser, PSID, SID_NAME_USE, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW,
        WTSUserName,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
        TerminateProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    use crate::error::ok;

    // `ProcessCommandLineInformation` (PROCESSINFOCLASS 60). ntdll is not in the `windows` crate's
    // generated bindings, so the one call is declared here; this is a documented, PEB-free query
    // that returns a UNICODE_STRING pointing at the command line.
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xC000_0004;
    const STATUS_BUFFER_TOO_SMALL: u32 = 0xC000_0023;

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(
            processhandle: HANDLE,
            processinformationclass: u32,
            processinformation: *mut core::ffi::c_void,
            processinformationlength: u32,
            returnlength: *mut u32,
        ) -> i32;
    }

    /// A `HANDLE` closed on drop.
    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn open_process(
        pid: u32,
        access: windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS,
    ) -> Option<OwnedHandle> {
        let handle = unsafe { OpenProcess(access, false, pid) }.ok()?;
        if handle.is_invalid() {
            None
        } else {
            Some(OwnedHandle(handle))
        }
    }

    /// `(pid, image name)` for every process in the Toolhelp snapshot, sorted by name/pid.
    fn snapshot() -> CliResult<Vec<(u32, String)>> {
        let handle =
            unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(|error| {
                CliError::failure("proc_error", format!("CreateToolhelp32Snapshot: {error}"))
            })?;
        let handle = OwnedHandle(handle);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut rows: Vec<(u32, String)> = Vec::new();
        let mut ok = unsafe { Process32FirstW(handle.0, &mut entry) }.is_ok();
        while ok {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            rows.push((
                entry.th32ProcessID,
                String::from_utf16_lossy(&entry.szExeFile[..end]),
            ));
            ok = unsafe { Process32NextW(handle.0, &mut entry) }.is_ok();
        }
        rows.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        Ok(rows)
    }

    fn query_image_path(handle: HANDLE) -> Option<String> {
        let mut buffer = vec![0u16; 32_768];
        let mut size = buffer.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR::from_raw(buffer.as_mut_ptr()),
                &mut size,
            )
        }
        .ok()?;
        Some(String::from_utf16_lossy(&buffer[..size as usize]))
    }

    /// The command line via `NtQueryInformationProcess(ProcessCommandLineInformation)`.
    fn query_command_line(handle: HANDLE) -> Option<String> {
        let mut size: u32 = 2048;
        for _ in 0..4 {
            let mut buffer = vec![0u8; size as usize];
            let mut returned: u32 = 0;
            let status = unsafe {
                NtQueryInformationProcess(
                    handle,
                    PROCESS_COMMAND_LINE_INFORMATION,
                    buffer.as_mut_ptr() as *mut core::ffi::c_void,
                    size,
                    &mut returned,
                )
            };
            if status == 0 {
                if buffer.len() < 16 {
                    return None;
                }
                let length = u16::from_ne_bytes([buffer[0], buffer[1]]) as usize;
                let pointer = usize::from_ne_bytes([
                    buffer[8], buffer[9], buffer[10], buffer[11], buffer[12], buffer[13],
                    buffer[14], buffer[15],
                ]) as *const u16;
                if pointer.is_null() || length == 0 {
                    return Some(String::new());
                }
                if length > 32_768 * 2 {
                    return None;
                }
                let slice = unsafe { std::slice::from_raw_parts(pointer, length / 2) };
                return Some(String::from_utf16_lossy(slice));
            }
            let status_u = status as u32;
            if status_u == STATUS_INFO_LENGTH_MISMATCH || status_u == STATUS_BUFFER_TOO_SMALL {
                if returned == 0 {
                    return None;
                }
                size = returned.clamp(2048, 1024 * 1024);
                continue;
            }
            // Access denied and every other status: the command line is simply not readable.
            return None;
        }
        None
    }

    fn session_of(pid: u32) -> Option<u32> {
        let mut session = 0u32;
        unsafe { ProcessIdToSessionId(pid, &mut session) }
            .ok()
            .map(|_| session)
    }

    fn lookup_sid(sid: PSID) -> Option<(String, String)> {
        let mut name_len = 0u32;
        let mut domain_len = 0u32;
        let mut sid_type = SID_NAME_USE(0);
        let _ = unsafe {
            LookupAccountSidW(
                PCWSTR::null(),
                sid,
                None,
                &mut name_len,
                None,
                &mut domain_len,
                &mut sid_type,
            )
        };
        if name_len == 0 {
            return None;
        }
        let mut name_buffer = vec![0u16; name_len as usize];
        let mut domain_buffer = vec![0u16; domain_len as usize];
        let mut sid_type = SID_NAME_USE(0);
        let domain_arg = if domain_buffer.is_empty() {
            None
        } else {
            Some(PWSTR::from_raw(domain_buffer.as_mut_ptr()))
        };
        unsafe {
            LookupAccountSidW(
                PCWSTR::null(),
                sid,
                Some(PWSTR::from_raw(name_buffer.as_mut_ptr())),
                &mut name_len,
                domain_arg,
                &mut domain_len,
                &mut sid_type,
            )
        }
        .ok()?;
        let name = utf16_prefix(&name_buffer, name_len);
        let domain = utf16_prefix(&domain_buffer, domain_len);
        Some((domain, name))
    }

    /// `(domain, user)` of a process's token.
    fn owner_of_pid(pid: u32) -> Option<(String, String)> {
        let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.ok()?;
        let token = OwnedHandle(token);
        let mut needed = 0u32;
        let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
        if needed == 0 {
            return None;
        }
        let mut buffer = vec![0u8; needed as usize];
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
                needed,
                &mut needed,
            )
        }
        .ok()?;
        if buffer.len() < std::mem::size_of::<TOKEN_USER>() {
            return None;
        }
        let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
        lookup_sid(user.User.Sid)
    }

    fn format_owner(domain: &str, name: &str) -> String {
        if domain.is_empty() {
            name.to_owned()
        } else {
            format!("{domain}\\{name}")
        }
    }

    fn read_process(
        pid: u32,
        name: String,
        with_owner: bool,
        want_path: bool,
        want_cmdline: bool,
    ) -> ProcessInfo {
        let session = session_of(pid);
        let mut path = String::new();
        let mut cmdline = String::new();
        if let Some(handle) = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
            if want_path {
                path = query_image_path(handle.0).unwrap_or_default();
            }
            if want_cmdline {
                cmdline = query_command_line(handle.0).unwrap_or_default();
            }
        }
        let owner = if with_owner {
            owner_of_pid(pid).map(|(domain, name)| format_owner(&domain, &name))
        } else {
            None
        };
        ProcessInfo {
            name,
            pid,
            session,
            path,
            cmdline,
            owner,
        }
    }

    /// All processes except the caller, with path/cmdline/session (and optionally owner).
    pub(super) fn processes(with_owner: bool) -> CliResult<Vec<ProcessInfo>> {
        let self_pid = unsafe { GetCurrentProcessId() };
        let rows = snapshot()?;
        let mut out = Vec::with_capacity(rows.len());
        for (pid, name) in rows {
            if pid == self_pid {
                continue;
            }
            out.push(read_process(pid, name, with_owner, true, true));
        }
        Ok(out)
    }

    pub(super) fn list(
        name: Option<&str>,
        cmdline: Option<&str>,
        with_owner: bool,
    ) -> CliResult<Value> {
        let all = processes(with_owner)?;
        let filtered: Vec<ProcessInfo> = all
            .into_iter()
            .filter(|process| matches_filters(process, name, cmdline))
            .collect();
        Ok(list_document(&filtered))
    }

    /// Kill one PID after re-checking its live image path against the install root. Returns the
    /// error string for a failed target.
    fn terminate_one(pid: u32, install: Option<&Path>) -> Result<(), String> {
        let handle = open_process(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION)
            .ok_or_else(|| "cannot open the process (not found or access denied)".to_owned())?;
        let current_path = query_image_path(handle.0).unwrap_or_default();
        if let Some(install) = install {
            if current_path.is_empty() {
                return Err("path_not_under_install: the executable path is unreadable".to_owned());
            }
            if !path_is_under(&current_path, &install.to_string_lossy()) {
                return Err(format!(
                    "path_not_under_install: {} is not under {}",
                    current_path,
                    install.display()
                ));
            }
        }
        unsafe { TerminateProcess(handle.0, 1) }
            .map_err(|error| format!("TerminateProcess failed: {error}"))
    }

    fn failure_document(error: CliError, killed: &[u32], failed: &[(u32, String)]) -> CliError {
        error.with_extra(json!({
            "killed": killed,
            "failed": failed
                .iter()
                .map(|(pid, error)| json!({ "pid": pid, "error": error }))
                .collect::<Vec<_>>(),
        }))
    }

    fn success_document(killed: &[u32], failed: &[(u32, String)]) -> Value {
        ok(json!({
            "killed": killed,
            "failed": failed
                .iter()
                .map(|(pid, error)| json!({ "pid": pid, "error": error }))
                .collect::<Vec<_>>(),
        }))
    }

    pub(super) fn kill(
        pid: Option<u32>,
        name: Option<&str>,
        cmdline: Option<&str>,
        install: Option<&Path>,
    ) -> CliResult<Value> {
        let self_pid = unsafe { GetCurrentProcessId() };
        let mut killed: Vec<u32> = Vec::new();
        let mut failed: Vec<(u32, String)> = Vec::new();

        if let Some(pid) = pid {
            if pid == self_pid {
                return Err(failure_document(
                    CliError::failure(
                        "refusing_to_kill_self",
                        "proc kill will not terminate the running summrise-ops process itself",
                    ),
                    &killed,
                    &[(pid, "refusing_to_kill_self".to_owned())],
                ));
            }
            match terminate_one(pid, install) {
                Ok(()) => killed.push(pid),
                Err(error) => failed.push((pid, error)),
            }
        } else if let Some(pattern) = name {
            let rows = snapshot()?;
            let mut targets: Vec<(u32, String)> = Vec::new();
            for (pid, process_name) in rows {
                if pid == self_pid || !glob_match(pattern, &process_name, true) {
                    continue;
                }
                // Read the command line and executable path only for name matches.
                let Some(handle) = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
                    // A process we cannot even open cannot match --cmdline and cannot be killed;
                    // when no --install/--cmdline filter is given, still record the failed target.
                    if cmdline.is_none() && install.is_none() {
                        targets.push((pid, process_name));
                    }
                    continue;
                };
                let process_cmdline = query_command_line(handle.0).unwrap_or_default();
                let process_path = query_image_path(handle.0).unwrap_or_default();
                if let Some(needle) = cmdline {
                    if !contains_ignore_case(&process_cmdline, needle) {
                        continue;
                    }
                }
                if let Some(install) = install {
                    if process_path.is_empty()
                        || !path_is_under(&process_path, &install.to_string_lossy())
                    {
                        continue;
                    }
                }
                targets.push((pid, process_name));
            }
            if targets.is_empty() {
                return Err(failure_document(
                    CliError::failure("no_match", format!("no process matched --name {pattern:?}")),
                    &killed,
                    &failed,
                ));
            }
            for (pid, _name) in targets {
                match terminate_one(pid, install) {
                    Ok(()) => killed.push(pid),
                    Err(error) => failed.push((pid, error)),
                }
            }
        } else {
            return Err(CliError::usage(
                "missing_target",
                "proc kill needs --pid or --name PATTERN",
            ));
        }

        if failed.is_empty() && !killed.is_empty() {
            Ok(success_document(&killed, &failed))
        } else {
            let message = if failed.is_empty() {
                "no process was terminated".to_owned()
            } else {
                format!("{} process(es) could not be terminated", failed.len())
            };
            Err(failure_document(
                CliError::failure("kill_failed", message),
                &killed,
                &failed,
            ))
        }
    }

    pub(super) fn wait_gone(
        name: &str,
        install: Option<&Path>,
        timeout_ms: u64,
    ) -> CliResult<Value> {
        let self_pid = unsafe { GetCurrentProcessId() };
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut attempts: u32 = 0;
        loop {
            attempts = attempts.saturating_add(1);
            let rows = snapshot()?;
            let mut remaining = 0u32;
            for (pid, process_name) in rows {
                if pid == self_pid || !glob_match(name, &process_name, true) {
                    continue;
                }
                if let Some(install) = install {
                    let eligible = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)
                        .map(|handle| {
                            let path = query_image_path(handle.0).unwrap_or_default();
                            !path.is_empty() && path_is_under(&path, &install.to_string_lossy())
                        })
                        .unwrap_or(false);
                    if !eligible {
                        continue;
                    }
                }
                remaining += 1;
            }
            if remaining == 0 {
                return Ok(ok(json!({
                    "name": name,
                    "gone": true,
                    "attempts": attempts,
                })));
            }
            if Instant::now() >= deadline {
                return Err(CliError::failure(
                    "timeout",
                    format!(
                        "{remaining} process(es) matching {name:?} still running after {timeout_ms} ms"
                    ),
                )
                .with_extra(json!({
                    "name": name,
                    "gone": false,
                    "attempts": attempts,
                    "remaining": remaining,
                })));
            }
            let remaining_time = deadline.saturating_duration_since(Instant::now());
            let wait = remaining_time.min(Duration::from_millis(POLL_INTERVAL_MS));
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
    }

    fn wts_string(
        session: u32,
        class: windows::Win32::System::RemoteDesktop::WTS_INFO_CLASS,
    ) -> Option<String> {
        let mut buffer = PWSTR::null();
        let mut bytes = 0u32;
        unsafe { WTSQuerySessionInformationW(None, session, class, &mut buffer, &mut bytes) }
            .ok()?;
        if buffer.is_null() || bytes == 0 {
            return None;
        }
        let units = (bytes as usize) / 2;
        let slice = unsafe { std::slice::from_raw_parts(buffer.0, units) };
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = String::from_utf16_lossy(&slice[..end]);
        unsafe { WTSFreeMemory(buffer.0 as *mut core::ffi::c_void) };
        Some(text)
    }

    pub(super) fn session_user() -> CliResult<Value> {
        let self_pid = unsafe { GetCurrentProcessId() };
        let rows = snapshot()?;
        let explorer = rows
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case("explorer.exe"));
        let (session_id, explorer_pid) = match explorer {
            Some((pid, _)) => (session_of(*pid).unwrap_or(0), Some(*pid)),
            None => (session_of(self_pid).unwrap_or(0), None),
        };
        let (domain, user_name) = match explorer.and_then(|(pid, _)| owner_of_pid(*pid)) {
            Some(pair) => pair,
            None => {
                let user = wts_string(session_id, WTSUserName).unwrap_or_default();
                let domain = wts_string(session_id, WTSDomainName).unwrap_or_default();
                (domain, user)
            }
        };
        let user = format_owner(&domain, &user_name);
        Ok(ok(json!({
            "session_id": session_id,
            "user": user,
            "domain": domain,
            "user_name": user_name,
            "explorer_pid": explorer_pid,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, cmdline: &str) -> ProcessInfo {
        ProcessInfo {
            name: name.to_owned(),
            pid: 42,
            session: Some(1),
            path: "C:\\Program Files\\Summrise\\summrise-device.exe".to_owned(),
            cmdline: cmdline.to_owned(),
            owner: None,
        }
    }

    #[test]
    fn name_glob_and_cmdline_substring_filters() {
        let device = info("summrise-device.exe", "--port 18080 --install C:\\Summrise");
        assert!(matches_filters(&device, Some("summrise-device.exe"), None));
        assert!(matches_filters(&device, Some("SUMMRISE-*"), None));
        assert!(!matches_filters(&device, Some("summrise-launch.exe"), None));
        assert!(matches_filters(&device, None, Some("--port 18080")));
        assert!(matches_filters(&device, None, Some("PORT 18080")));
        assert!(!matches_filters(&device, None, Some("--port 9999")));
        assert!(matches_filters(
            &device,
            Some("summrise-*"),
            Some("--install")
        ));
        assert!(!matches_filters(&device, Some("other*"), Some("--install")));
    }

    #[test]
    fn install_guard_is_case_insensitive_and_boundary_checked() {
        let install = Path::new("C:\\Program Files\\Summrise");
        assert!(eligible_for_install(
            "c:\\program files\\summrise\\versions\\2.2.16\\summrise-device.exe",
            Some(install)
        ));
        assert!(!eligible_for_install(
            "C:\\Program Files\\SummriseEvil\\summrise-device.exe",
            Some(install)
        ));
        assert!(!eligible_for_install("", Some(install)));
        assert!(eligible_for_install("", None));
        assert!(eligible_for_install("C:\\Other\\x.exe", None));
    }

    #[test]
    fn list_document_shape_includes_optional_owner() {
        let mut device = info("summrise-device.exe", "--port 18080");
        device.session = None;
        device.path = String::new();
        device.cmdline = String::new();
        let mut owned = info("explorer.exe", "");
        owned.owner = Some("DOMAIN\\user".to_owned());
        let document = list_document(&[device, owned]);
        assert_eq!(document["ok"], serde_json::json!(true));
        let rows = document["processes"].as_array().unwrap();
        assert_eq!(rows[0]["name"], serde_json::json!("summrise-device.exe"));
        assert!(rows[0]["session"].is_null());
        assert_eq!(rows[0]["path"], serde_json::json!(""));
        assert!(rows[0].get("owner").is_none());
        assert_eq!(rows[1]["owner"], serde_json::json!("DOMAIN\\user"));
    }

    #[test]
    fn utf16_prefix_keeps_the_full_reported_name() {
        // `LookupAccountSidW` success lengths exclude the NUL terminator: the old
        // saturating_sub(1) turned `13122` into `1312` and `Administrator` into `Administrato`.
        let name: Vec<u16> = "13122".encode_utf16().collect();
        let domain: Vec<u16> = "DESKTOP-9VH92BJ".encode_utf16().collect();
        assert_eq!(utf16_prefix(&name, 5), "13122");
        assert_eq!(utf16_prefix(&domain, 15), "DESKTOP-9VH92BJ");
        let admin: Vec<u16> = "Administrator".encode_utf16().collect();
        assert_eq!(utf16_prefix(&admin, 13), "Administrator");
        assert_eq!(
            utf16_prefix(&name, 99),
            "13122",
            "a length past the buffer is clamped"
        );
        assert_eq!(utf16_prefix(&[], 0), "");
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_proc_is_unsupported() {
        assert_eq!(
            list(None, None, false, false).unwrap_err().code,
            "unsupported_platform"
        );
        assert_eq!(
            kill(Some(1), None, None, None).unwrap_err().code,
            "unsupported_platform"
        );
        assert_eq!(
            wait_gone("x.exe", None, 10).unwrap_err().code,
            "unsupported_platform"
        );
        assert_eq!(session_user().unwrap_err().code, "unsupported_platform");
    }
}

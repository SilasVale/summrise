//! Windows service control through the SCM API: query, start, stop, wait and ensure-running.
//!
//! The old installer ran `sc.exe query | findstr` and `sc.exe start/stop`, and the launcher used
//! the SCM API; this module is the one implementation for the ops CLI. State strings are lowercase
//! (`running`, `stopped`, `start_pending`, ...) and match the `--state running|stopped` flag.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use serde_json::Value;

use crate::error::{CliError, CliResult};

/// The Summrise service name (the launcher's service).
pub const DEFAULT_SERVICE_NAME: &str = "SummriseLaunch";
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const POLL_INTERVAL_MS: u64 = 200;

/// Map a Windows `SERVICE_STATUS_CURRENT_STATE` numeric value to the stable lowercase name. Pure so
/// it can be tested without the Windows API.
pub fn state_name_from_raw(raw: u32) -> &'static str {
    match raw {
        1 => "stopped",
        2 => "start_pending",
        3 => "stop_pending",
        4 => "running",
        5 => "continue_pending",
        6 => "pause_pending",
        7 => "paused",
        _ => "unknown",
    }
}

/// What `wait` and `ensure-running` are waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum DesiredState {
    Running,
    Stopped,
}

impl DesiredState {
    pub fn name(self) -> &'static str {
        match self {
            DesiredState::Running => "running",
            DesiredState::Stopped => "stopped",
        }
    }
}

/// `service status --name NAME`: exit 0 even when the service is absent (`exists:false`,
/// `state:"unknown"`).
#[cfg(windows)]
pub fn status(name: &str) -> CliResult<Value> {
    windows_impl::status(name)
}

#[cfg(windows)]
pub fn start(name: &str, timeout_ms: u64) -> CliResult<Value> {
    windows_impl::start(name, timeout_ms)
}

#[cfg(windows)]
pub fn stop(name: &str, timeout_ms: u64) -> CliResult<Value> {
    windows_impl::stop(name, timeout_ms)
}

#[cfg(windows)]
pub fn wait(name: &str, desired: DesiredState, timeout_ms: u64) -> CliResult<Value> {
    windows_impl::wait(name, desired, timeout_ms)
}

#[cfg(windows)]
pub fn ensure_running(name: &str, timeout_ms: u64) -> CliResult<Value> {
    windows_impl::ensure_running(name, timeout_ms)
}

#[cfg(not(windows))]
fn unsupported<T>(command: &str) -> CliResult<T> {
    Err(CliError::unsupported(command))
}

#[cfg(not(windows))]
pub fn status(_name: &str) -> CliResult<Value> {
    unsupported("service status")
}

#[cfg(not(windows))]
pub fn start(_name: &str, _timeout_ms: u64) -> CliResult<Value> {
    unsupported("service start")
}

#[cfg(not(windows))]
pub fn stop(_name: &str, _timeout_ms: u64) -> CliResult<Value> {
    unsupported("service stop")
}

#[cfg(not(windows))]
pub fn wait(_name: &str, _desired: DesiredState, _timeout_ms: u64) -> CliResult<Value> {
    unsupported("service wait")
}

#[cfg(not(windows))]
pub fn ensure_running(_name: &str, _timeout_ms: u64) -> CliResult<Value> {
    unsupported("service ensure-running")
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use crate::error::ok;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, WIN32_ERROR,
    };
    use windows::Win32::System::Services::{
        CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
        StartServiceW, SC_HANDLE, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_CONTROL_STOP,
        SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP,
    };

    /// A `SC_HANDLE` closed on drop.
    struct ScHandle(SC_HANDLE);

    impl Drop for ScHandle {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = CloseServiceHandle(self.0);
                }
            }
        }
    }

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The Win32 error inside an HRESULT, when it is `HRESULT_FROM_WIN32`.
    fn win32_code(error: &windows::core::Error) -> Option<u32> {
        let raw = error.code().0 as u32;
        if raw & 0xFFFF_0000 == 0x8007_0000 {
            Some(raw & 0xFFFF)
        } else {
            None
        }
    }

    fn service_error(context: &str, name: &str, error: windows::core::Error) -> CliError {
        match win32_code(&error) {
            Some(code) if WIN32_ERROR(code) == ERROR_SERVICE_DOES_NOT_EXIST => CliError::refused(
                "not_found",
                format!("service {name} does not exist ({context}: {error})"),
            ),
            Some(code) if WIN32_ERROR(code) == windows::Win32::Foundation::ERROR_ACCESS_DENIED => {
                CliError::refused(
                    "access_denied",
                    format!("access denied for service {name} ({context}: {error}); elevation is required"),
                )
            }
            _ => CliError::failure(
                "service_error",
                format!("cannot {context} service {name}: {error}"),
            ),
        }
    }

    fn open_manager() -> CliResult<ScHandle> {
        let manager = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(|error| {
                CliError::failure("service_error", format!("OpenSCManagerW failed: {error}"))
            })?;
        Ok(ScHandle(manager))
    }

    /// Open a service; `Ok(None)` means it does not exist. Other errors are returned.
    fn open_service(name: &str, access: u32) -> CliResult<Option<(ScHandle, ScHandle)>> {
        let manager = open_manager()?;
        let wide = wide_null(name);
        match unsafe { OpenServiceW(manager.0, PCWSTR::from_raw(wide.as_ptr()), access) } {
            Ok(service) => Ok(Some((manager, ScHandle(service)))),
            Err(error) => {
                if win32_code(&error) == Some(ERROR_SERVICE_DOES_NOT_EXIST.0) {
                    Ok(None)
                } else {
                    Err(service_error("open", name, error))
                }
            }
        }
    }

    fn query_state(service: &SC_HANDLE, name: &str) -> CliResult<&'static str> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0u32;
        unsafe {
            QueryServiceStatusEx(
                *service,
                SC_STATUS_PROCESS_INFO,
                Some(std::slice::from_raw_parts_mut(
                    &mut status as *mut SERVICE_STATUS_PROCESS as *mut u8,
                    std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
                )),
                &mut needed,
            )
        }
        .map_err(|error| service_error("query", name, error))?;
        Ok(state_name_from_raw(status.dwCurrentState.0))
    }

    pub(super) fn status(name: &str) -> CliResult<Value> {
        let Some((_manager, service)) = open_service(name, SERVICE_QUERY_STATUS)? else {
            return Ok(ok(json!({
                "name": name,
                "exists": false,
                "state": "unknown",
            })));
        };
        let state = query_state(&service.0, name)?;
        Ok(ok(json!({
            "name": name,
            "exists": true,
            "state": state,
        })))
    }

    fn sleep_briefly(deadline: Instant) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait = remaining.min(Duration::from_millis(POLL_INTERVAL_MS));
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }

    /// Poll until the desired state is reached. `attempts` counts service queries (the first one
    /// included).
    fn wait_for_state(
        service: &SC_HANDLE,
        name: &str,
        desired: &'static str,
        timeout_ms: u64,
    ) -> CliResult<(String, u32)> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut attempts: u32 = 0;
        loop {
            attempts = attempts.saturating_add(1);
            let state = query_state(service, name)?;
            if state == desired {
                return Ok((state.to_owned(), attempts));
            }
            if Instant::now() >= deadline {
                return Err(CliError::failure(
                    "timeout",
                    format!(
                        "service {name} did not reach {desired} within {timeout_ms} ms (state {state})"
                    ),
                )
                .with_extra(json!({
                    "name": name,
                    "state": state,
                    "attempts": attempts,
                })));
            }
            sleep_briefly(deadline);
        }
    }

    pub(super) fn start(name: &str, timeout_ms: u64) -> CliResult<Value> {
        let Some((_manager, service)) = open_service(name, SERVICE_START | SERVICE_QUERY_STATUS)?
        else {
            return Err(CliError::refused(
                "not_found",
                format!("service {name} does not exist"),
            ));
        };
        let state = query_state(&service.0, name)?;
        if state == "running" {
            return Ok(ok(
                json!({ "name": name, "state": "running", "attempts": 1 }),
            ));
        }
        match unsafe { StartServiceW(service.0, None) } {
            Ok(()) => {}
            Err(error) => {
                // A concurrent start (or the service starting itself) is not a failure; the wait
                // below decides. Anything else is reported with its access-denied distinction.
                if win32_code(&error) != Some(ERROR_SERVICE_ALREADY_RUNNING.0) {
                    return Err(service_error("start", name, error));
                }
            }
        }
        let (state, attempts) = wait_for_state(&service.0, name, "running", timeout_ms)?;
        Ok(ok(
            json!({ "name": name, "state": state, "attempts": attempts }),
        ))
    }

    pub(super) fn stop(name: &str, timeout_ms: u64) -> CliResult<Value> {
        let Some((_manager, service)) = open_service(name, SERVICE_STOP | SERVICE_QUERY_STATUS)?
        else {
            return Err(CliError::refused(
                "not_found",
                format!("service {name} does not exist"),
            ));
        };
        let state = query_state(&service.0, name)?;
        if state == "stopped" {
            return Ok(ok(
                json!({ "name": name, "state": "stopped", "attempts": 1 }),
            ));
        }
        let mut raw_status = SERVICE_STATUS::default();
        match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut raw_status) } {
            Ok(()) => {}
            Err(error) => {
                // ERROR_SERVICE_NOT_ACTIVE (1062) means a concurrent stop won; wait for stopped.
                if win32_code(&error) != Some(1062) {
                    return Err(service_error("stop", name, error));
                }
            }
        }
        let (state, attempts) = wait_for_state(&service.0, name, "stopped", timeout_ms)?;
        Ok(ok(
            json!({ "name": name, "state": state, "attempts": attempts }),
        ))
    }

    pub(super) fn wait(name: &str, desired: DesiredState, timeout_ms: u64) -> CliResult<Value> {
        let Some((_manager, service)) = open_service(name, SERVICE_QUERY_STATUS)? else {
            return Err(CliError::refused(
                "not_found",
                format!("service {name} does not exist"),
            ));
        };
        let (state, attempts) = wait_for_state(&service.0, name, desired.name(), timeout_ms)?;
        Ok(ok(
            json!({ "name": name, "state": state, "attempts": attempts }),
        ))
    }

    pub(super) fn ensure_running(name: &str, timeout_ms: u64) -> CliResult<Value> {
        {
            let Some((_manager, service)) = open_service(name, SERVICE_QUERY_STATUS)? else {
                return Err(CliError::refused(
                    "not_found",
                    format!("service {name} does not exist"),
                ));
            };
            let state = query_state(&service.0, name)?;
            if state == "running" {
                return Ok(ok(
                    json!({ "name": name, "state": "running", "attempts": 1 }),
                ));
            }
        }
        start(name, timeout_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_state_names_are_lowercase() {
        assert_eq!(state_name_from_raw(1), "stopped");
        assert_eq!(state_name_from_raw(2), "start_pending");
        assert_eq!(state_name_from_raw(3), "stop_pending");
        assert_eq!(state_name_from_raw(4), "running");
        assert_eq!(state_name_from_raw(5), "continue_pending");
        assert_eq!(state_name_from_raw(6), "pause_pending");
        assert_eq!(state_name_from_raw(7), "paused");
        assert_eq!(state_name_from_raw(0), "unknown");
        assert_eq!(state_name_from_raw(99), "unknown");
    }

    #[test]
    fn desired_state_names_match_the_flag_values() {
        assert_eq!(DesiredState::Running.name(), "running");
        assert_eq!(DesiredState::Stopped.name(), "stopped");
    }
}

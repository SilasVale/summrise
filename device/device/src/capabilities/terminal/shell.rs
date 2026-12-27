//! The terminal capability's shell, clock and lock helpers: which program a create runs,
//! the platform default, the program lookup, and the shared clock and mutex accessors.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent re-exports the public
//! helpers and imports the private ones its registry code uses.

use super::*;

/// The environment variable an operator sets to name the Windows terminal shell.
///
/// `terminal.create` never discovers a shell on Windows: a create without a caller `shell` uses
/// this value, and with neither it refuses with [`PtyError::TerminalShellRequired`].
pub const TERMINAL_SHELL_ENV: &str = "SUMMRISE_TERMINAL_SHELL";

/// The shell a create runs: the caller's non-empty program, or the platform's configured default.
///
/// This is the single place the default is chosen, so the MCP surface can report the same shell
/// the capability started instead of guessing at it. On Windows the default is the operator's
/// [`TERMINAL_SHELL_ENV`]; with no caller shell and no configured value the create is refused. On
/// Unix the conventional `bash` remains the default and the configured value is not used for a
/// caller that names no shell.
pub fn resolve_shell(shell: Option<&str>) -> Result<String, PtyError> {
    match shell.filter(|program| !program.is_empty()) {
        Some(program) => Ok(program.to_owned()),
        None => default_shell(),
    }
}

/// The pure decision behind [`resolve_shell`], with the configured value supplied by the caller so
/// the rule is testable without changing the process environment.
///
/// A caller-named non-empty `shell` always wins. On Windows, a missing or empty caller shell falls
/// back to a non-empty configured value and otherwise refuses; no shell is discovered from `PATH`.
/// On Unix the default stays `bash`.
pub fn resolve_shell_with(
    shell: Option<&str>,
    configured: Option<&str>,
) -> Result<String, PtyError> {
    if let Some(program) = shell.filter(|program| !program.is_empty()) {
        return Ok(program.to_owned());
    }
    #[cfg(windows)]
    {
        if let Some(program) = configured.filter(|program| !program.is_empty()) {
            return Ok(program.to_owned());
        }
        Err(PtyError::TerminalShellRequired)
    }
    #[cfg(not(windows))]
    {
        let _ = configured;
        Ok("bash".to_owned())
    }
}

/// The shell a create starts when the client names none and the platform requires one.
///
/// On Unix this is `bash`; on Windows it is the operator's [`TERMINAL_SHELL_ENV`], or the refusal
/// when that is unset or empty. The MCP surface calls this so the shell it reports is exactly the
/// shell the capability started.
pub fn default_shell() -> Result<String, PtyError> {
    resolve_shell_with(None, std::env::var(TERMINAL_SHELL_ENV).ok().as_deref())
}

/// The operator-configured terminal shell, or `None` when [`TERMINAL_SHELL_ENV`] is unset or empty.
///
/// This is the fact `host.facts` publishes as `terminal_shell`; the page passes it as the `shell`
/// of a `pty` create.
pub fn configured_shell() -> Option<String> {
    std::env::var(TERMINAL_SHELL_ENV)
        .ok()
        .filter(|program| !program.is_empty())
}

/// The device's wall clock, in Unix milliseconds.
pub(super) fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
            .unwrap_or(0)
    })
}

/// The wall clock a claim is stamped with, in Unix milliseconds.
///
/// [`PtyRegistry::set_goal`] takes its time as an argument (a claim's time is the caller's to
/// supply, and a test supplies it); this is what the MCP dispatch supplies in production.
pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Lock a mutex, recovering the data from a poisoned lock instead of panicking a second time.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caller_named_shell_always_wins() {
        assert_eq!(
            resolve_shell_with(Some("/bin/sh"), None).expect("the caller's shell wins"),
            "/bin/sh"
        );
        assert_eq!(
            resolve_shell_with(Some("powershell.exe"), Some("cmd.exe"))
                .expect("the caller's shell wins over the configured value"),
            "powershell.exe"
        );
    }

    #[test]
    #[cfg(not(windows))]
    fn the_unix_default_is_bash_and_ignores_the_configured_value() {
        assert_eq!(
            resolve_shell_with(None, None).expect("unix has a default"),
            "bash"
        );
        assert_eq!(
            resolve_shell_with(None, Some("cmd.exe")).expect("unix keeps its default"),
            "bash"
        );
        assert_eq!(
            resolve_shell_with(Some(""), None).expect("an empty caller shell uses the default"),
            "bash"
        );
    }

    #[test]
    #[cfg(windows)]
    fn a_windows_shell_comes_only_from_the_caller_or_the_operator_env() {
        let missing = resolve_shell_with(None, None).expect_err("no implicit Windows shell");
        assert!(matches!(missing, PtyError::TerminalShellRequired));
        let sentence = missing.to_string();
        assert!(
            sentence.contains("terminal_shell_required")
                && sentence.contains("`shell`")
                && sentence.contains(TERMINAL_SHELL_ENV),
            "the refusal names the error, the field and the env var: {sentence}"
        );
        assert!(
            matches!(
                resolve_shell_with(Some(""), Some("")),
                Err(PtyError::TerminalShellRequired)
            ),
            "empty caller and configured values are both absent"
        );
        assert_eq!(
            resolve_shell_with(None, Some("C:\\Windows\\System32\\cmd.exe"))
                .expect("the configured shell is used"),
            "C:\\Windows\\System32\\cmd.exe"
        );
        assert_eq!(
            resolve_shell_with(None, Some("powershell.exe"))
                .expect("any explicit shell is allowed"),
            "powershell.exe"
        );
    }

    #[test]
    #[cfg(windows)]
    fn resolve_shell_reads_the_operator_env_and_needs_a_non_empty_value() {
        let previous = std::env::var_os(TERMINAL_SHELL_ENV);
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(value) => std::env::set_var(TERMINAL_SHELL_ENV, value),
                    None => std::env::remove_var(TERMINAL_SHELL_ENV),
                }
            }
        }
        let _restore = Restore(previous);

        std::env::remove_var(TERMINAL_SHELL_ENV);
        assert!(matches!(
            resolve_shell(None),
            Err(PtyError::TerminalShellRequired)
        ));
        assert!(matches!(
            resolve_shell(Some("")),
            Err(PtyError::TerminalShellRequired)
        ));

        std::env::set_var(TERMINAL_SHELL_ENV, "");
        assert!(matches!(
            resolve_shell(None),
            Err(PtyError::TerminalShellRequired)
        ));

        std::env::set_var(TERMINAL_SHELL_ENV, "powershell.exe");
        assert_eq!(
            resolve_shell(None).expect("the configured shell starts"),
            "powershell.exe"
        );
        assert_eq!(
            resolve_shell(Some("cmd.exe")).expect("the caller's shell wins"),
            "cmd.exe"
        );
    }
}

//! Shell resolution and the small helpers every terminal path shares: the platform
//! default shell, program lookup, size validation, the typed unknown-session refusal,
//! the clock and the poison-recovering lock.
//!
//! Split out of `capabilities::terminal` as a pure move. The parent re-exports the three
//! public resolvers and privately imports the helpers, so every existing path and every
//! submodule's `super::*` glob keep resolving.

use super::*;

#[cfg(test)]
mod tests;

/// A typed refusal for an id the caller sent.
pub(super) fn unknown(id: &SessionId) -> PtyError {
    PtyError::UnknownSession {
        id: id.as_str().to_owned(),
    }
}

/// Reject a terminal size outside `1..=MAX_DIMENSION`.
pub(super) fn validate_size(rows: u16, cols: u16) -> Result<(), PtyError> {
    if rows == 0 || cols == 0 || rows > MAX_DIMENSION || cols > MAX_DIMENSION {
        return Err(PtyError::InvalidSize {
            rows,
            cols,
            max: MAX_DIMENSION,
        });
    }
    Ok(())
}

/// The shell a create runs: the caller's non-empty program, or the platform default.
///
/// This is the single place the default is chosen, so the MCP surface can report the same shell the
/// capability started instead of guessing at it.
pub fn resolve_shell(shell: Option<&str>) -> String {
    shell
        .filter(|program| !program.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(default_shell)
}

/// The shell a create starts when the client names none.
///
/// `pwsh` is the only shell the old agent supports on Windows (Windows PowerShell 5.1's PSReadLine
/// re-echoes console input and draws continuation prompts); on Unix the conventional `bash`. The MCP
/// surface calls this so the shell it reports is exactly the shell the capability started.
pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        // `pwsh` first, because it is the better terminal. But a Windows device without PowerShell 7
        // is a device that cannot open a terminal at all, which the canary proved: `terminal.create`
        // answered "cannot start pwsh ... (os error 2)". Windows PowerShell 5.1 re-echoes input and
        // draws continuation prompts, and `cmd.exe` is worse still — a bad terminal beats no
        // terminal, and the MCP surface reports the shell it actually started, so the client is
        // never guessing.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let directories: Vec<std::path::PathBuf> = std::env::split_paths(&path).collect();
        let extensions = [".exe", ".cmd", ".bat", ""];
        for candidate in ["pwsh.exe", "pwsh", "powershell.exe", "cmd.exe"] {
            if find_program(candidate, &directories, &extensions).is_some() {
                return candidate.to_owned();
            }
        }
        "cmd.exe".to_owned()
    }
    #[cfg(not(windows))]
    {
        "bash".to_owned()
    }
}

/// The first `directories/<name><extension>` that is a file.
///
/// Compiled on Windows (where the shell fallback uses it) and in tests (where the rule is tested);
/// a Unix release has no fallback to make.
///
/// A pure function so the fallback rule is testable without a machine that happens to have (or lack)
/// a given shell: the caller supplies the directories and the extension list.
#[cfg(any(windows, test))]
pub fn find_program(
    name: &str,
    directories: &[std::path::PathBuf],
    extensions: &[&str],
) -> Option<std::path::PathBuf> {
    if name.contains(std::path::MAIN_SEPARATOR) {
        let direct = std::path::PathBuf::from(name);
        return direct.is_file().then_some(direct);
    }
    for directory in directories {
        for extension in extensions {
            // A name that already carries the extension is not given a second one.
            let file = if extension.is_empty() || name.ends_with(extension) {
                directory.join(name)
            } else {
                directory.join(format!("{name}{extension}"))
            };
            if file.is_file() {
                return Some(file);
            }
        }
    }
    None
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

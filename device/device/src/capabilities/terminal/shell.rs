//! The terminal capability's shell, clock and lock helpers: which program a create runs,
//! the platform default, the program lookup, and the shared clock and mutex accessors.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent re-exports the public
//! helpers and imports the private ones its registry code uses.

use super::*;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_shell_names_the_platform_default() {
        // A pure test: the default program is the platform's, and spawning it would only add an
        // environment assumption (a runner without `bash`) to a rule about argument resolution.
        assert_eq!(resolve_shell(None), default_shell());
        assert_eq!(resolve_shell(Some("")), default_shell());
        assert_eq!(resolve_shell(Some("/bin/sh")), "/bin/sh");
    }

    #[test]
    fn the_shell_fallback_finds_the_first_candidate_that_exists() {
        let root = std::env::temp_dir().join(format!("summrise-shell-{}", std::process::id()));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).expect("first");
        std::fs::create_dir_all(&second).expect("second");
        std::fs::write(second.join("powershell.exe"), b"stub").expect("stub");
        let directories = [first.clone(), second.clone()];

        assert_eq!(
            find_program("powershell.exe", &directories, &[".exe", ""]),
            Some(second.join("powershell.exe")),
            "a shell that exists in a later directory is found"
        );
        assert_eq!(
            find_program("pwsh.exe", &directories, &[".exe", ""]),
            None,
            "a shell that exists nowhere is not invented"
        );

        // A name that already carries its extension is not given a second one.
        assert_eq!(
            find_program("powershell.exe", &directories, &[".exe"]),
            Some(second.join("powershell.exe"))
        );

        // A path is checked as given, not searched for.
        assert_eq!(
            find_program(
                &second.join("powershell.exe").to_string_lossy(),
                &[],
                &[".exe"]
            ),
            Some(second.join("powershell.exe"))
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}

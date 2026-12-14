//! The first run, the window's profile and the session the process runs in.
//!
//! Split out of `app.rs`: where the console window keeps its cookies, where the one-time
//! first-run marker lives, and the session id the window diagnostics refuse in session 0.
//! `browser_session` is the one public item; the parent re-exports it for `main.rs`.

use super::*;

/// Whether this user has seen the first-run panel.
#[cfg(windows)]
pub(super) fn first_run_pending() -> bool {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    !std::path::PathBuf::from(base)
        .join("Summrise")
        .join("first-run")
        .exists()
}

#[cfg(not(windows))]
pub(super) fn first_run_pending() -> bool {
    false
}

/// Record that the first-run panel was attempted, so it is a one-time event rather than a browser
/// tab at every logon.
#[cfg(windows)]
pub(super) fn mark_first_run() {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let directory = std::path::PathBuf::from(base).join("Summrise");
    let _ = std::fs::create_dir_all(&directory);
    if let Err(error) = std::fs::write(directory.join("first-run"), b"opened\n") {
        crate::note(&format!("cannot record the first-run marker: {error}"));
    }
}

#[cfg(not(windows))]
pub(super) fn mark_first_run() {}

/// Where the console window keeps its profile — cookies, storage, the signed-in session.
#[cfg(windows)]
pub(super) fn profile_dir() -> Option<std::path::PathBuf> {
    // `%LOCALAPPDATA%\Summrise` is the per-user directory this process owns; when the environment does
    // not name one, a signed-in browser profile in `%TEMP%` is a cookie jar other local users can read,
    // so the answer is "no persistent profile" rather than "somewhere else".
    let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let dir = base.join("Summrise").join("webview");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The session this process runs in, for the one diagnostic that can only run in a visible one.
#[cfg(windows)]
pub(super) fn current_session_id() -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: this process's own id is always a live process, and `session` is a valid out-parameter
    // the call writes on success.
    let ok = unsafe {
        windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(
            std::process::id(),
            &mut session,
        )
    };
    (ok != 0).then_some(session)
}

/// `--browser-session`: one request to the 9444 door, answering on the exit code.
///
/// The same call the Browser row makes, without a tray or a mutex. There is no fallback here: the
/// diagnostic exists to prove whether the door answered, and opening a console window instead would
/// hide the very failure it was invoked to report.
pub fn browser_session() -> i32 {
    match browser::open() {
        Ok(()) => {
            crate::note(&format!(
                "browser-session: the door at {} opened one session",
                browser::CONTROL
            ));
            0
        }
        Err(error) => {
            crate::note(&format!("browser-session: {error}"));
            2
        }
    }
}

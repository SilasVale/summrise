//! The Summrise tray and window.
//!
//! A Windows user's eye-level view of one device: a dot that says whether the app is serving, and one
//! click to the operator's console (or, when the console is unreachable, the device's own panel).
//!
//! **This binary is installer-owned.** The canary update swaps `summrise-device.exe` and nothing else, so
//! a change here reaches a machine through `SummriseSetup`, not through a release document; docs/RELEASE.md
//! carries the procedure and the reason. Its startup lines go to `%LOCALAPPDATA%\Summrise\shell.log`,
//! because a tray that does not appear is otherwise a process with no message.
//!
//! The device itself is two runtimes with no UI: `summrise-launch` supervises `summrise-device`, and
//! every action is granted and audited by the console. This binary is deliberately outside that
//! boundary — it holds no credential and can do nothing but read a loopback health document and open
//! a URL. That is what lets it exist without becoming a second update path or a second authorization
//! surface.

#![cfg_attr(windows, windows_subsystem = "windows")]
// The Win32 surface in this crate documents every unsafe block with its invariant; keep it that way.
#![deny(clippy::undocumented_unsafe_blocks)]

#[cfg(not(windows))]
fn main() {
    eprintln!("summrise-shell: the tray and the window are Windows-only");
    std::process::exit(1);
}

#[cfg(windows)]
mod app;
// The 9444 browser-session door: a hand-written loopback request, portable so its exact bytes and
// its refusal parse are tested where no Electron host or tray exists.
#[cfg_attr(not(windows), allow(dead_code))]
mod browser;
// Which page a window opens: the console when one is configured and answers, the device's own
// panel otherwise. Portable so the decision's tests run in CI's Linux job, where the tray cannot.
#[cfg_attr(not(windows), allow(dead_code))]
mod console;
// Portable on purpose: the probe's and the helper channel's tests run in CI's Linux job, where the
// tray itself cannot.
#[cfg_attr(not(windows), allow(dead_code))]
mod health;
#[cfg_attr(not(windows), allow(dead_code))]
mod helper;
#[cfg_attr(not(windows), allow(dead_code))]
mod helper_runtime;
// The desktop chrome's rows: portable, so the ids/labels/chords are tested where no tray can be.
#[cfg_attr(not(windows), allow(dead_code))]
mod menu;
// The device's port is a deployment choice, so the tray and the helper resolve it instead of naming it.
#[cfg_attr(not(windows), allow(dead_code))]
mod port;

mod logging;
pub use logging::note;
#[cfg(windows)]
mod helper_role;

#[cfg(windows)]
fn main() {
    // A DIAGNOSTIC, A FALLBACK AND A BROWSER-SESSION REQUEST: ALL ONE-SHOT, DECIDED BEFORE THE
    // MUTEX. The tray menu is a click on a machine this project is often not sitting at, so "Open
    // console does nothing" was reported twice without a way to separate the menu wiring from the
    // window: `--check-window` builds the same window and WebView2 view the menu builds, waits for
    // the page to load, and answers on the log and the exit code. `--panel` is the supported
    // fallback: one visible window on the device's own panel, with no tray. `--browser-session`
    // asks the existing 9444 door for one session, with no tray, no mutex and no fallback window.
    match app::mode_from_args(std::env::args()) {
        app::Mode::CheckWindow => {
            let code = app::check_window();
            std::process::exit(code);
        }
        app::Mode::Fallback => {
            let code = app::show_panel();
            std::process::exit(code);
        }
        app::Mode::BrowserSession => {
            // THE DOOR, ONCE, AND THE EXIT CODE IS THE ANSWER. No tray and no mutex: this is the
            // same call the Browser row makes, provable from a scheduled task.
            let code = app::browser_session();
            std::process::exit(code);
        }
        app::Mode::Tray => {}
    }
    let _lease = match helper_role::RoleLease::acquire(
        &helper_role::production_lease_name(),
        std::time::Duration::ZERO,
    ) {
        Ok(Some(lease)) => lease,
        Ok(None) => {
            // A second launch asks for the icon back rather than becoming a second tray: signal the
            // running instance to re-add it, and only then exit.
            if app::signal_wake() {
                note("another instance owns the tray; asked it to re-add the icon");
            } else {
                note("another instance owns the tray and did not answer the wake signal");
            }
            return;
        }
        Err(_) => {
            note("shell lease: unavailable");
            std::process::exit(70);
        }
    };
    note("starting");
    if let Err(error) = app::run() {
        note(&format!("exited: {error}"));
        eprintln!("summrise-shell: {error}");
        std::process::exit(1);
    }
}

//! Dedicated native child: deliberately includes no tray, window or application event loop.
#![cfg_attr(windows, windows_subsystem = "windows")]
// The Win32 surface in this crate documents every unsafe block with its invariant; keep it that way.
#![deny(clippy::undocumented_unsafe_blocks)]
#[cfg(windows)]
mod helper;
#[cfg(windows)]
mod helper_role;
#[cfg(windows)]
mod helper_runtime;
mod layout;
#[cfg(windows)]
mod logging;
#[cfg(windows)]
mod port;
#[cfg(windows)]
pub use logging::note;

fn main() {
    if std::env::args_os().len() != 1 {
        std::process::exit(64);
    }
    #[cfg(windows)]
    std::process::exit(helper_role::run());
    #[cfg(not(windows))]
    std::process::exit(1);
}

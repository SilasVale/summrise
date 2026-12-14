//! The About box and the console label it prints.
//!
//! Split out of `app.rs`: the one place that turns the console configuration into words, and
//! the native About box. `console_label` is also what the copied diagnostics quote.

use super::*;

/// The console this process is configured to use, in words, without probing. A machine with no
/// console is a supported deployment (the local page is the whole surface), so it says that rather
/// than showing an empty field.
pub(super) fn console_label() -> String {
    console::configured().unwrap_or_else(|| "Not configured; opens the local page".to_owned())
}

/// A small, native About box: the product, the build, and the two addresses this shell opens.
#[cfg(windows)]
pub(super) fn show_about() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

    let text = format!(
        "Summrise {VERSION}\n\nConsole: {}\nLocal page on this device: {}\nShell log: %LOCALAPPDATA%\\Summrise\\shell.log\n\nQuitting closes this tray and window. The device service runs separately; this process holds no credential.",
        console_label(),
        local_react()
    );
    let wide = |value: &str| -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        std::ffi::OsStr::new(value)
            .encode_wide()
            .chain(Some(0))
            .collect()
    };
    let text = wide(&text);
    let title = wide("About Summrise");
    // SAFETY: both strings are NUL-terminated and outlive the call; no owner window is needed.
    unsafe {
        MessageBoxW(0, text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
    }
}

#[cfg(not(windows))]
pub(super) fn show_about() {}

//! The clipboard and the log folder: what the tray's Copy rows put where.
//!
//! Split out of `app.rs`: the diagnostics text an operator pastes into a support thread and
//! the folder it names. Nothing here is public; the parent imports the three handlers.

use super::*;

/// Put the local page's address on the clipboard. It is the one address an operator can paste into
/// a browser on this machine without knowing the port or the install layout.
#[cfg(windows)]
pub(super) fn copy_panel_address() {
    copy_text(local_react(), "local page address");
}

#[cfg(not(windows))]
fn copy_panel_address() {}

/// Copy the facts support asks for first: the shell build, the health answer, the two URLs and the
/// log path. No token, no grant, no device identity.
#[cfg(windows)]
pub(super) fn copy_diagnostics() {
    let state = health::probe(health_addr());
    let log = std::env::var_os("LOCALAPPDATA")
        .map(|base| {
            std::path::PathBuf::from(base)
                .join("Summrise")
                .join("shell.log")
                .display()
                .to_string()
        })
        .unwrap_or_else(|| "(no LOCALAPPDATA)".to_owned());
    let text = format!(
        "Summrise shell {VERSION}\nHealth: {state:?}\nConsole: {}\nLocal page: {}\nShell log: {log}\n",
        console_label(),
        local_react()
    );
    copy_text(&text, "diagnostics");
}

#[cfg(not(windows))]
fn copy_diagnostics() {}

#[cfg(windows)]
fn copy_text(text: &str, what: &str) {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the strings live through the calls; the clipboard owns the allocation only after
    // SetClipboardData succeeds, and every failure path frees what was allocated.
    unsafe {
        if OpenClipboard(0) == 0 {
            crate::note(&format!("cannot open the clipboard to copy the {what}"));
            return;
        }
        let _ = EmptyClipboard();
        let bytes = text.len() * std::mem::size_of::<u16>();
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if handle.is_null() {
            let _ = CloseClipboard();
            crate::note("cannot allocate the clipboard buffer");
            return;
        }
        let target = GlobalLock(handle);
        if target.is_null() {
            let _ = GlobalFree(handle);
            let _ = CloseClipboard();
            crate::note("cannot lock the clipboard buffer");
            return;
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), target as *mut u16, text.len());
        let _ = GlobalUnlock(handle);
        if SetClipboardData(CF_UNICODETEXT as u32, handle as isize) == 0 {
            let _ = CloseClipboard();
            crate::note(&format!("cannot put the {what} on the clipboard"));
            return;
        }
        let _ = CloseClipboard();
        crate::note(&format!("copied the {what}"));
    }
}

/// Open the per-user directory that holds `shell.log`; the first thing support asks for.
#[cfg(windows)]
pub(super) fn open_log_folder() {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let directory = std::path::PathBuf::from(base).join("Summrise");
    let _ = std::fs::create_dir_all(&directory);
    open_url(&directory.to_string_lossy());
}

#[cfg(not(windows))]
fn open_log_folder() {}

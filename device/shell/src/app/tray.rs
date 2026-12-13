//! The tray, its icon and the menu rows behind it.
//!
//! Split out of `app.rs`: the tray is the shell's only surface when the console window is
//! closed, and its icon is the process's face. `signal_wake` stays public through the parent's
//! `pub use`, because `main.rs` names `crate::app::signal_wake`.

use super::*;

/// The brand mark, rendered from `brand/icon.png` at the two sizes the shell needs. The tray is 16 px
/// because that is what Windows draws; the window is 32 px because that is what a title bar and a
/// task switcher ask for.
const TRAY_RGBA: &[u8] = include_bytes!("../../assets/tray-16.rgba");
const WINDOW_RGBA: &[u8] = include_bytes!("../../assets/window-32.rgba");

/// One colour for each thing the dot can say.
const OK: [u8; 4] = [0x2f, 0xbf, 0x6f, 0xff];
const BAD: [u8; 4] = [0xd7, 0x3a, 0x2a, 0xff];
const UNKNOWN: [u8; 4] = [0x9a, 0x9a, 0x9a, 0xff];

/// The dot's colour and the sentence under the cursor.
pub(super) fn describe(state: &State) -> ([u8; 4], String) {
    match state {
        State::Up(health) => {
            let version = health.version.as_deref().unwrap_or("unknown version");
            let channel = health.channel.as_deref().unwrap_or("no channel");
            if health.status == "ok" {
                (
                    OK,
                    format!("Summrise {version} · {channel} · this device is serving"),
                )
            } else {
                (
                    BAD,
                    format!("Summrise {version} · the device reports {}", health.status),
                )
            }
        }
        State::Down(reason) => (BAD, format!("Summrise: {reason}")),
    }
}

/// The brand mark, with a status badge when the device is not serving.
///
/// The icon is the product's face, not a coloured dot: a dot says "some program is running" and the
/// mark says which program. Green is the mark alone; anything else gets a five-pixel badge in the
/// corner, ringed so it reads against the orange.
pub(super) fn tray_icon(colour: [u8; 4]) -> Result<Icon, tray_icon::BadIcon> {
    const SIZE: usize = 16;
    let mut rgba = TRAY_RGBA.to_vec();
    if colour != OK {
        for y in 9..15 {
            for x in 9..15 {
                let edge = x == 9 || y == 9 || x == 14 || y == 14;
                let at = (y * SIZE + x) * 4;
                let pixel = if edge {
                    [0x1f, 0x1f, 0x1f, 0xff]
                } else {
                    colour
                };
                rgba[at..at + 4].copy_from_slice(&pixel);
            }
        }
    }
    Icon::from_rgba(rgba, SIZE as u32, SIZE as u32)
}

/// The same mark for the window's title bar and the task switcher.
pub(super) fn window_icon() -> Option<tao::window::Icon> {
    tao::window::Icon::from_rgba(WINDOW_RGBA.to_vec(), 32, 32).ok()
}

/// Ask the shell to open `url` with whatever the operator's default browser is.
pub(super) fn open_url(url: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let wide = |text: &str| -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    // Kept as text for the failure line: the UTF-16 buffer below is what goes to the shell, and
    // printing that buffer wrote code units into the log instead of the address that failed.
    let shown = url.to_owned();
    let url = wide(url);
    let verb = wide("open");
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let answer = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            0,
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    // The return is an HINSTANCE whose value above 32 means "started". A failure here used to be
    // invisible — the menu item simply did nothing, which is exactly the report it produced — so the
    // log now carries the code, and the tray boot is unaffected either way.
    if answer as usize <= 32 {
        crate::note(&format!(
            "cannot open {shown} in the browser (ShellExecuteW answered {})",
            answer as usize
        ));
    }
}

/// The tray, built from scratch: the menu, the icon and the tooltip.
///
/// It is a function rather than three lines in `run` because a re-add after a reconnect needs a
/// SECOND tray object, and a tray without its menu is a tray whose items do nothing.
pub(super) fn build_tray(tooltip: &str) -> Result<tray_icon::TrayIcon, Box<dyn std::error::Error>> {
    // **THE MODEL COMES FIRST, THE PRODUCT ROWS AFTER.** The Session and Window sections are the
    // tray's copy of the desktop chrome; a separator closes each section, so the last one divides
    // them from the product rows. Every item is held in `items` until `Menu::with_items` has taken
    // its clone, exactly as the previous eight-item build did.
    let model_rows = model_menu_items();
    // The labels are the model's names for its groups; the tray renders the sections flat, so the
    // startup line is where a reader sees which rows came from where.
    let labels: Vec<&str> = crate::menu::sections()
        .iter()
        .map(|section| section.label)
        .collect();
    crate::note(&format!("tray sections: {}", labels.join(", ")));
    let mut items: Vec<&dyn IsMenuItem> = Vec::with_capacity(model_rows.len() + 12);
    let mut next = 0;
    let section_separators: Vec<PredefinedMenuItem> = crate::menu::sections()
        .iter()
        .map(|_| PredefinedMenuItem::separator())
        .collect();
    for (index, section) in crate::menu::sections().iter().enumerate() {
        for _ in section.rows {
            items.push(&model_rows[next]);
            next += 1;
        }
        items.push(&section_separators[index]);
    }
    let (
        console_item,
        panel_item,
        update_item,
        copy_item,
        diagnostics_item,
        about_item,
        logs_item,
        quit_item,
    ) = menu_items();
    // The two dividers the product rows already had, bound here because the menu borrows every
    // item until it has taken its own copy.
    let product_separator = PredefinedMenuItem::separator();
    let quit_separator = PredefinedMenuItem::separator();
    items.push(&console_item);
    items.push(&panel_item);
    items.push(&update_item);
    items.push(&copy_item);
    items.push(&diagnostics_item);
    items.push(&product_separator);
    items.push(&about_item);
    items.push(&logs_item);
    items.push(&quit_separator);
    items.push(&quit_item);
    let menu = Menu::with_items(&items)?;
    // The menu has taken its own copies of the items, so the borrows can go.
    drop(items);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(tray_icon(UNKNOWN)?)
        .with_tooltip(tooltip)
        .build()?;
    Ok(tray)
}

/// The name of the event a second instance signals.
fn wake_name() -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    OsStr::new("Local\\SummriseShell.Wake")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Create (or open) this session's wake event and return its handle for the listener thread.
pub(super) fn wake_event() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    let name = wake_name();
    // SAFETY: a NUL-terminated name and a null security descriptor; the handle is a real handle or 0.
    let handle = unsafe {
        windows_sys::Win32::System::Threading::CreateEventW(
            std::ptr::null_mut(),
            0,
            0,
            name.as_ptr(),
        )
    };
    (handle != 0).then_some(handle)
}

/// Tell the running instance to put its icon back; returns false when there is none to tell.
pub fn signal_wake() -> bool {
    let name = wake_name();
    // SAFETY: `EVENT_MODIFY_STATE` is the minimal access for `SetEvent`; the handle is closed here.
    let handle = unsafe {
        windows_sys::Win32::System::Threading::OpenEventW(
            windows_sys::Win32::System::Threading::EVENT_MODIFY_STATE,
            0,
            name.as_ptr(),
        )
    };
    if handle == 0 {
        return false;
    }
    // SAFETY: `handle` is the live event handle opened above with EVENT_MODIFY_STATE, the access
    // SetEvent requires; it is closed below and not used afterwards.
    let signalled = unsafe { windows_sys::Win32::System::Threading::SetEvent(handle) } != 0;
    // SAFETY: `handle` was returned by OpenEventW and is closed exactly once, here, after the last
    // use; no other owner exists.
    unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
    signalled
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::health::Health;

    #[test]
    fn a_serving_device_is_a_green_dot_naming_the_version_and_channel() {
        let (colour, tooltip) = describe(&State::Up(Health {
            status: "ok".to_owned(),
            version: Some("0.3.29".to_owned()),
            channel: Some("canary".to_owned()),
        }));
        assert_eq!(colour, OK);
        assert!(tooltip.contains("0.3.29"), "{tooltip}");
        assert!(tooltip.contains("canary"), "{tooltip}");
    }
    #[test]
    fn a_device_that_says_it_is_not_ok_is_red_and_quotes_it() {
        let (colour, tooltip) = describe(&State::Up(Health {
            status: "degraded".to_owned(),
            version: None,
            channel: None,
        }));
        assert_eq!(colour, BAD);
        assert!(tooltip.contains("degraded"), "{tooltip}");
        assert!(tooltip.contains("unknown version"), "{tooltip}");
    }
    #[test]
    fn an_unreachable_device_is_red_and_carries_the_reason() {
        let (colour, tooltip) = describe(&State::Down("connection refused".to_owned()));
        assert_eq!(colour, BAD);
        assert!(tooltip.contains("connection refused"), "{tooltip}");
    }
}

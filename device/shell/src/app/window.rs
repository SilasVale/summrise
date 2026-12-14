//! The console window: opening, closing and zooming it, and remembering where it was.
//!
//! Split out of `app.rs`, which keeps the process itself (the tray, the menu model, the
//! fallback window and the modes). `Ui` and `Wake` still live there: this module owns what is
//! done TO the one window the process holds, not the types the event loop is built from.

use super::*;

/// The size the console opens at, and the size below which it is not a usable console.
const WINDOW_DEFAULT: (u32, u32) = (1280, 840);
const WINDOW_MIN: (u32, u32) = (960, 640);

/// How much of its natural size the console is drawn at. `wry`'s zoom is WebView2's own zoom factor,
/// so 1.0 is the page at its designed size; the menu's row range is 50 % to 200 % in ten-percent
/// steps, exactly what the legacy host's zoom roles did.
const ZOOM_MIN: f64 = 0.5;
const ZOOM_MAX: f64 = 2.0;
pub(super) const ZOOM_STEP: f64 = 0.1;

/// Bring a window that already exists back in front.
///
/// **A MINIMIZED WINDOW IGNORES `set_visible(true)` AND `set_focus()`.** tao's `apply_diff` returns
/// early when no flag changed, and its `set_focus` skips activating a minimized window, so a click on
/// "Open console" with the window minimized looked exactly like a dead menu item.
fn bring_forward(window: &tao::window::Window) {
    window.set_minimized(false);
    window.set_visible(true);
    window.set_focus();
}

/// Show the console window, building it if this is the first time (or the last one was closed).
///
/// `fragment` is a one-shot deep link the NEW window must open with. An existing window is only
/// brought forward here: replacing its page would drop the console's open sessions, so a deep link
/// against a live window goes through [`open_fragment`] and the page's own hash reader.
pub(super) fn open_console(
    target: &tao::event_loop::EventLoopWindowTarget<Wake>,
    ui: &mut Option<Ui>,
    profile: &mut Option<wry::WebContext>,
    zoom: f64,
    fragment: Option<&str>,
) {
    if let Some(ui) = ui.as_ref() {
        bring_forward(&ui.window);
        return;
    }
    // **WHICH PAGE, DECIDED BEFORE THE WINDOW EXISTS.** The console is probed once per open; an
    // unreachable (or absent) console opens the device-local page instead of a WebView2 error page.
    // Resolving here rather than in `run` means a console that came back is used on the next click.
    let page = window_target();
    if page == local_react() {
        crate::note("console unreachable or not configured; opening the local page");
    } else {
        crate::note(&format!("opening the console at {page}"));
    }
    let url = match fragment {
        Some(fragment) => format!("{page}{fragment}"),
        None => page.clone(),
    };
    let (width, height, position) = saved_window_geometry();
    let mut builder = WindowBuilder::new()
        .with_title("Summrise")
        .with_window_icon(window_icon())
        .with_inner_size(tao::dpi::PhysicalSize::new(width, height))
        .with_min_inner_size(tao::dpi::PhysicalSize::new(WINDOW_MIN.0, WINDOW_MIN.1))
        .with_visible(true);
    if let Some(position) = position {
        builder = builder.with_position(position);
    }
    let window = match builder.build(target) {
        Ok(window) => window,
        Err(error) => {
            // A menu click that does nothing is a dead button; the log is where it says why.
            crate::note(&format!("cannot build the console window: {error}"));
            return;
        }
    };
    // THE PROFILE IS THE POINT: without it every "Open console" is a new, logged-out browser and the
    // console's token page is what the operator sees each time.
    let built = match profile_dir() {
        Some(dir) => {
            let context = profile.get_or_insert_with(|| wry::WebContext::new(Some(dir)));
            WebViewBuilder::new_with_web_context(context)
                .with_url(url.as_str())
                .build(&window)
        }
        None => WebViewBuilder::new().with_url(url.as_str()).build(&window),
    };
    match built {
        Ok(view) => {
            // **THE ZOOM IS RE-APPLIED BY THE REBUILD.** A closed window takes its zoom with it, and
            // a window action can be the click that rebuilds it; a fresh view that ignored the stored
            // factor would silently return the operator to 100 %.
            if let Err(error) = view.zoom(zoom) {
                crate::note(&format!("cannot apply the stored zoom {zoom:.1}: {error}"));
            }
            // A click that worked leaves a line too: without it, "the menu does nothing" and "the
            // menu opened a window I closed" look the same from this side of the machine.
            crate::note(&format!("window built for {url}"));
            *ui = Some(Ui { window, view, page });
        }
        Err(error) => {
            // WebView2 is part of Windows 10 and later, but a machine can have the runtime removed
            // or broken; without this line the window closes itself and the menu looks dead.
            crate::note(&format!(
                "cannot build the WebView2 view for {url}: {error}"
            ));
            window.set_visible(false);
        }
    }
}

/// Apply the zoom to the window, building it first with that zoom when there is none.
pub(super) fn zoom_window(
    target: &tao::event_loop::EventLoopWindowTarget<Wake>,
    ui: &mut Option<Ui>,
    profile: &mut Option<wry::WebContext>,
    zoom: f64,
) {
    if ui.is_none() {
        // The build path applies the stored zoom, so the new window opens at the operator's size.
        open_console(target, ui, profile, zoom, None);
        return;
    }
    if let Some(ui) = ui.as_ref() {
        match ui.view.zoom(zoom) {
            Ok(()) => crate::note(&format!("zoom {zoom:.1}")),
            Err(error) => crate::note(&format!("cannot set the zoom to {zoom:.1}: {error}")),
        }
    }
}

/// The next zoom factor: whole ten-percent steps, clamped to the range the rows offer.
pub(super) fn stepped_zoom(current: f64, delta: f64) -> f64 {
    (((current + delta) * 10.0).round() / 10.0).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Close and drop the window; the tray keeps running, so the next click rebuilds it.
pub(super) fn close_window(ui: &mut Option<Ui>) {
    if ui.is_none() {
        crate::note("close-window: no window is open");
        return;
    }
    drop_window(ui);
    crate::note("closed the window; the tray stays");
}

/// Take the window down, dropping the view before its window (the view borrows the window's handle).
pub(super) fn drop_window(ui: &mut Option<Ui>) {
    let Some(ui) = ui.take() else {
        return;
    };
    // Remember the geometry before the window goes; the next open restores it.
    save_window_geometry(&ui.window);
    let Ui { window, view, .. } = ui;
    drop(view);
    drop(window);
}

/// Open a console deep link: build the window on it, or hand it to the page already running.
///
/// A view on the console takes the fragment as its hash, so the console's own reader consumes the
/// request without a reload (the open sessions and the sign-in survive). A view on the local page
/// gets the whole address, because the local page has no reader for the console's fragment.
pub(super) fn open_fragment(
    fragment: &str,
    target: &tao::event_loop::EventLoopWindowTarget<Wake>,
    ui: &mut Option<Ui>,
    profile: &mut Option<wry::WebContext>,
    zoom: f64,
) {
    let page = window_target();
    if page == local_react() {
        // The deep link is the console's: the local page has no Connect dialog and no Browser view
        // to receive it, and a page that ignored the request would look like a dead row. Say why
        // and show what this machine does have.
        crate::note("console unreachable; deep link needs the console");
        open_url(&page);
        return;
    }
    let url = format!("{page}{fragment}");
    crate::note(&format!("deep link {url}"));
    let Some(mut current) = ui.take() else {
        // No window: build it ON the fragment, so the page's first render already knows the request
        // instead of racing a hash written after the load.
        open_console(target, ui, profile, zoom, Some(fragment));
        return;
    };
    if current.page == local_react() {
        match current.view.load_url(&url) {
            Ok(()) => {
                current.page = page;
                crate::note(&format!("window loaded the deep link at {url}"));
            }
            Err(error) => crate::note(&format!("cannot load the deep link at {url}: {error}")),
        }
    } else {
        // A JSON string, not string interpolation: the fragment is data, and a quote in it must not
        // become script.
        let script = format!(
            "window.location.hash = {};",
            serde_json::to_string(fragment).unwrap_or_else(|_| "\"\"".to_owned())
        );
        match current.view.evaluate_script(&script) {
            Ok(()) => crate::note(&format!("window took the deep link {fragment}")),
            Err(error) => crate::note(&format!("cannot send the deep link {fragment}: {error}")),
        }
    }
    // **A DEEP LINK IS A CLICK, AND A CLICK MUST BE SEEN.** The request can arrive while the console
    // is minimized or behind another window; handing it to the page would open the dialog out of
    // sight. Bringing the window forward is the same step Open console takes, and it is why the
    // existing-window path is still a visible response to the row.
    bring_forward(&current.window);
    *ui = Some(current);
}

/// Where the window's last usable size is kept, beside the WebView2 profile.
#[cfg(windows)]
fn window_state_path() -> Option<std::path::PathBuf> {
    let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(base.join("Summrise").join("window.json"))
}

/// The last size and position, clamped to the window's usable range. A corrupt or absent file
/// means the default: a remembered number must never make the window disappear. A position is only
/// restored when it still overlaps the virtual desktop, so unplugging a monitor cannot strand the
/// window off-screen.
#[cfg(windows)]
fn saved_window_geometry() -> (u32, u32, Option<tao::dpi::PhysicalPosition<i32>>) {
    let Some(path) = window_state_path() else {
        return (WINDOW_DEFAULT.0, WINDOW_DEFAULT.1, None);
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return (WINDOW_DEFAULT.0, WINDOW_DEFAULT.1, None);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (WINDOW_DEFAULT.0, WINDOW_DEFAULT.1, None);
    };
    let width = value
        .get("width")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(WINDOW_DEFAULT.0 as u64) as u32;
    let height = value
        .get("height")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(WINDOW_DEFAULT.1 as u64) as u32;
    let (width, height) = clamp_window_size(width, height);
    let position = value
        .get("x")
        .and_then(serde_json::Value::as_i64)
        .zip(value.get("y").and_then(serde_json::Value::as_i64))
        .and_then(|(x, y)| visible_position(x as i32, y as i32, width, height));
    (width, height, position)
}

/// Keep a remembered size inside the range a console can actually use.
fn clamp_window_size(width: u32, height: u32) -> (u32, u32) {
    (
        width.clamp(WINDOW_MIN.0, 3840),
        height.clamp(WINDOW_MIN.1, 2160),
    )
}

/// Whether a window at `x,y` still has a useful part on the virtual desktop. A window entirely off
/// every monitor is a window the operator cannot reach.
fn within_virtual(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    virtual_x: i32,
    virtual_y: i32,
    virtual_width: i32,
    virtual_height: i32,
) -> bool {
    let right = x.saturating_add(width as i32);
    let bottom = y.saturating_add(height as i32);
    right > virtual_x + 50
        && x < virtual_x + virtual_width - 50
        && bottom > virtual_y + 50
        && y < virtual_y + virtual_height - 50
}

#[cfg(windows)]
fn visible_position(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Option<tao::dpi::PhysicalPosition<i32>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    // SAFETY: GetSystemMetrics reads a process-wide value and has no failure mode for these indexes.
    let (virtual_x, virtual_y, virtual_width, virtual_height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    within_virtual(
        x,
        y,
        width,
        height,
        virtual_x,
        virtual_y,
        virtual_width,
        virtual_height,
    )
    .then_some(tao::dpi::PhysicalPosition::new(x, y))
}

#[cfg(not(windows))]
fn visible_position(
    _x: i32,
    _y: i32,
    _width: u32,
    _height: u32,
) -> Option<tao::dpi::PhysicalPosition<i32>> {
    None
}

/// Remember the window's size and position for the next open. Best effort: a read-only profile is
/// not a reason to fail a close.
#[cfg(windows)]
pub(super) fn save_window_geometry(window: &tao::window::Window) {
    let Some(path) = window_state_path() else {
        return;
    };
    let size = window.inner_size();
    if size.width < WINDOW_MIN.0 || size.height < WINDOW_MIN.1 {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut value = serde_json::json!({
        "width": size.width,
        "height": size.height,
    });
    if let Ok(position) = window.outer_position() {
        value["x"] = serde_json::json!(position.x);
        value["y"] = serde_json::json!(position.y);
    }
    if let Err(error) = std::fs::write(&path, value.to_string()) {
        crate::note(&format!("cannot remember the window geometry: {error}"));
    }
}

/// Build the console window once, then exit — the menu's own code path without a menu.
///
/// Answers through the log (which a headless machine can be asked for) and through the exit code: 0
/// means a window and a WebView2 view were created for the same target the menu would open — the
/// console when it answers, the local page otherwise — 1 means one of the two failed and the log
/// names which. The event loop runs for a moment because a tao window is only real once it is
/// pumping messages.
#[cfg(windows)]
pub fn check_window() -> i32 {
    // SESSION 0 HAS NO WINDOW STATION A GUI CAN USE. Run from a service context, the event loop never
    // arrives at its first `NewEvents(Init)` and the process hangs; the answer is to refuse by name,
    // not to wait. A caller that wants the real answer runs this in the operator's session.
    match current_session_id() {
        Some(0) => {
            crate::note("check-window: this is session 0, which has no interactive desktop");
            return 2;
        }
        None => {
            crate::note("check-window: cannot read the session id");
            return 2;
        }
        Some(_) => {}
    }
    // The same decision the menu makes, recorded before the event loop so a headless caller can
    // read which page this run proves. A console probe can wait up to its connect timeout; that is
    // the price of not opening an error page.
    let page = window_target();
    crate::note(&format!("check-window: opening {page}"));
    // `build()` is not fallible in tao 0.34; the call can panic on a thread that already owns an
    // event loop, which is a programming error this diagnostic cannot see from inside.
    let event_loop = EventLoopBuilder::<Wake>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    // `run` never returns: every exit this diagnostic has is a `process::exit` in an arm, so there is
    // no success value to carry out of it.
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let Ok(window) = WindowBuilder::new()
                    .with_title("Summrise")
                    .with_window_icon(window_icon())
                    .with_visible(true)
                    .build(target)
                else {
                    crate::note("check-window: the window could not be built");
                    std::process::exit(1);
                };
                // A PERSISTENT PROFILE, so the operator signs in once. The default is a per-process temporary
                // directory: every "Open console" was a new, logged-out browser, and the console's token page was
                // what the window showed every time.
                let mut context = profile_dir().map(|dir| wry::WebContext::new(Some(dir)));
                let built = match context.as_mut() {
                    Some(context) => WebViewBuilder::new_with_web_context(context)
                        .with_url(page.as_str())
                        .build(&window),
                    None => WebViewBuilder::new().with_url(page.as_str()).build(&window),
                };
                match built {
                    Ok(_view) => {
                        crate::note(&format!("check-window: window and view built for {page}"))
                    }
                    Err(error) => {
                        crate::note(&format!("check-window: no WebView2 view: {error}"));
                        std::process::exit(1);
                    }
                }
                let proxy = proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(3));
                    let _ = proxy.send_event(Wake::Quit);
                    // A DIAGNOSTIC MUST NOT BE ABLE TO HANG. On a session-0 desktop this process
                    // blocked in the event loop after the window was created and never came back;
                    // the hard stop is what turns "no answer" into an exit code.
                    std::thread::sleep(Duration::from_secs(2));
                    std::process::exit(0);
                });
            }
            Event::UserEvent(Wake::Quit) => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    })
}

#[cfg(not(windows))]
pub fn check_window() -> i32 {
    1
}

/// Open the device-local React page in one window, and exit when the operator closes it.
///
/// This is the supported fallback: one visible window on the device-local React page, with no tray,
/// no helper, no first-run marker, no saved geometry and no reconnect task. It answers on the exit
/// code: 2 for a session that cannot show a window, 1 when the window or its WebView2 view cannot be
/// built, and 0 when the window closes (tao exits the process on [`ControlFlow::Exit`]).
#[cfg(windows)]
pub fn show_panel() -> i32 {
    // SESSION 0 HAS NO WINDOW STATION A GUI CAN USE, exactly as for `--check-window`: the event
    // loop would never arrive at its first `NewEvents(Init)`, so waiting there is a process with no
    // window and no answer. The caller gets a named refusal instead.
    match current_session_id() {
        Some(0) => {
            crate::note("fallback: this is session 0, which has no interactive desktop");
            return 2;
        }
        None => {
            crate::note("fallback: cannot read the session id");
            return 2;
        }
        Some(_) => {}
    }
    // THE SUPPORTED FALLBACK IS THE DEVICE-LOCAL REACT PAGE, never the console: it is the page the
    // installed device already serves, and it needs no console, credential or helper.
    let page = local_react();
    crate::note(&format!("fallback: opening {page}"));
    // `build()` is not fallible in tao 0.34; the call can panic on a thread that already owns an
    // event loop, which is a programming error this window cannot see from inside.
    let event_loop = EventLoopBuilder::<Wake>::with_user_event().build();
    // Held for the life of the loop, exactly as `run` holds its window: dropping either the view or
    // the window closes it, and the WebContext must outlive the view or the profile goes with it.
    let mut ui: Option<(tao::window::Window, wry::WebView)> = None;
    let mut profile: Option<wry::WebContext> = None;
    // `run` never returns: every exit here is a `process::exit` in an arm or tao's own exit for
    // `ControlFlow::Exit`, so there is no success value to carry out of it.
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let window = match WindowBuilder::new()
                    .with_title("Summrise local page")
                    .with_window_icon(window_icon())
                    .with_visible(true)
                    .build(target)
                {
                    Ok(window) => window,
                    Err(error) => {
                        crate::note(&format!("fallback: the window could not be built: {error}"));
                        show_error_box(
                            "Summrise local page",
                            "The local page window could not be opened.\n\nShell log:\n%LOCALAPPDATA%\\Summrise\\shell.log",
                        );
                        std::process::exit(1);
                    }
                };
                // A PERSISTENT PROFILE, so the device's own pages keep their state between opens;
                // this is the profile the console window uses too.
                let built = match profile_dir() {
                    Some(dir) => {
                        let context = profile.get_or_insert_with(|| wry::WebContext::new(Some(dir)));
                        WebViewBuilder::new_with_web_context(context)
                            .with_url(page)
                            .build(&window)
                    }
                    None => WebViewBuilder::new().with_url(page).build(&window),
                };
                match built {
                    Ok(view) => {
                        ui = Some((window, view));
                        crate::note(&format!("fallback: window and view built for {page}"));
                    }
                    Err(error) => {
                        crate::note(&format!("fallback: no WebView2 view: {error}"));
                        show_error_box(
                            "Summrise local page",
                            "The local page could not be displayed because its WebView2 view could not be created.\n\nWebView2 may be missing or damaged.\nShell log:\n%LOCALAPPDATA%\\Summrise\\shell.log",
                        );
                        std::process::exit(1);
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // THE WINDOW IS THE WHOLE PROCESS. Closing it is quitting, so the view is dropped
                // before its window and the loop exits with code 0.
                if let Some((window, view)) = ui.take() {
                    drop(view);
                    drop(window);
                }
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    })
}

/// A native, visible failure. A GUI-subsystem process has no console, so a fallback that cannot
/// build its view must not exit silently and leave a dead click behind.
#[cfg(windows)]
fn show_error_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let wide = |value: &str| -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        std::ffi::OsStr::new(value)
            .encode_wide()
            .chain(Some(0))
            .collect()
    };
    let text = wide(text);
    let title = wide(title);
    // SAFETY: both strings are NUL-terminated and outlive the call; no owner window is needed.
    unsafe {
        MessageBoxW(0, text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remembered_window_size_cannot_hide_the_console() {
        assert_eq!(clamp_window_size(0, 0), WINDOW_MIN);
        assert_eq!(clamp_window_size(10_000, 10_000), (3840, 2160));
        assert_eq!(clamp_window_size(1280, 840), WINDOW_DEFAULT);
    }

    #[test]
    fn an_offscreen_window_position_is_not_restored() {
        assert!(within_virtual(100, 100, 1280, 840, 0, 0, 2560, 1440));
        assert!(within_virtual(-100, 100, 1280, 840, 0, 0, 2560, 1440));
        assert!(!within_virtual(-2000, 100, 1280, 840, 0, 0, 2560, 1440));
        assert!(!within_virtual(100, 3000, 1280, 840, 0, 0, 2560, 1440));
    }

    /// 50 %..200 % in whole ten-percent steps: the ends clamp instead of wrapping or drifting.
    #[test]
    fn the_zoom_rows_move_in_ten_percent_steps_and_stop_at_the_ends() {
        assert_eq!(stepped_zoom(1.0, ZOOM_STEP), 1.1);
        assert_eq!(stepped_zoom(1.1, -ZOOM_STEP), 1.0);
        assert_eq!(stepped_zoom(0.5, ZOOM_STEP), 0.6);
        assert_eq!(stepped_zoom(ZOOM_MAX, ZOOM_STEP), ZOOM_MAX);
        assert_eq!(stepped_zoom(ZOOM_MIN, -ZOOM_STEP), ZOOM_MIN);
    }
}

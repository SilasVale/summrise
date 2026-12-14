//! The tray's menu: the product rows, the model rows and what a click does.
//!
//! Split out of `app.rs`. The name `menu` here is the shell's menu assembly; the row model
//! itself is `crate::menu`, so this module names it explicitly.

use crate::menu;

use super::window::{
    close_window, open_console, open_fragment, stepped_zoom, zoom_window, ZOOM_STEP,
};
use super::*;

use tray_icon::menu::accelerator::Accelerator;
/// The eight product rows, with the ids the event handler matches.
///
/// **THE IDS ARE EXPLICIT, AND THAT IS THE FIX FOR "THE MENU DOES NOTHING".** `MenuItem::new` with
/// `None` mints an id of its own, so the handler compared `open-console` against a generated string
/// and no item — Quit included — ever ran. A menu item without the id the handler matches is a
/// button wired to nothing, so the wiring is a function that a test can read.
pub(super) fn menu_items() -> (
    MenuItem,
    MenuItem,
    MenuItem,
    MenuItem,
    MenuItem,
    MenuItem,
    MenuItem,
    MenuItem,
) {
    (
        MenuItem::with_id(OPEN_CONSOLE, "Open Console window", true, None),
        MenuItem::with_id(OPEN_PANEL, "Open local page in browser", true, None),
        MenuItem::with_id(UPDATE_STATUS, "View updates on the local page", true, None),
        MenuItem::with_id(COPY_PANEL, "Copy local page address", true, None),
        MenuItem::with_id(COPY_DIAGNOSTICS, "Copy shell diagnostics", true, None),
        MenuItem::with_id(ABOUT, format!("About Summrise {VERSION}"), true, None),
        MenuItem::with_id(OPEN_LOGS, "Open shell log folder", true, None),
        MenuItem::with_id(QUIT, "Quit tray and window", true, None),
    )
}

/// The model's rows as tray items, in display order.
///
/// One item per row, built from the same [`menu::Row`] the click is looked up by. A chord that does
/// not parse leaves the row enabled and unaccelerated and says so in the log: the tray must not
/// panic in release over one string, and a row that lost its chord is still a working row.
pub(super) fn model_menu_items() -> Vec<MenuItem> {
    menu::sections()
        .iter()
        .flat_map(|section| section.rows.iter())
        .map(menu_item)
        .collect()
}

/// One model row as a tray item; the accelerator is parsed once, here.
fn menu_item(row: &menu::Row) -> MenuItem {
    let accelerator = row
        .accelerator
        .and_then(|text| match text.parse::<Accelerator>() {
            Ok(accelerator) => Some(accelerator),
            Err(error) => {
                crate::note(&format!(
                    "the accelerator {text:?} for the tray row {} does not parse: {error}",
                    row.id
                ));
                None
            }
        });
    MenuItem::with_id(row.id, row.label, true, accelerator)
}

/// Do what a menu row says.
///
/// The match over [`menu::Action`] is exhaustive: a new action in the model is a compile error until
/// this function says what it does, and the event handler looks the row up by id instead of keeping a
/// second string-to-action table.
pub(super) fn perform(
    action: menu::Action,
    target: &tao::event_loop::EventLoopWindowTarget<Wake>,
    ui: &mut Option<Ui>,
    profile: &mut Option<wry::WebContext>,
    zoom: &mut f64,
) {
    match action {
        menu::Action::NewTerminal => open_fragment(NEW_TERMINAL_LINK, target, ui, profile, *zoom),
        menu::Action::NewSsh => open_fragment(NEW_SSH_LINK, target, ui, profile, *zoom),
        menu::Action::NewSerial => open_fragment(NEW_SERIAL_LINK, target, ui, profile, *zoom),
        // **THE 9444 DOOR FIRST, THE CONSOLE VIEW SECOND.** The Electron host's route opens a real
        // OS browser window through CDP; the console's Browser view is the documented fallback when
        // that host is not running. The failure is logged as its own sentence before the fallback,
        // so "the console opened instead" never hides why the door did not.
        menu::Action::NewBrowser => match browser::open() {
            Ok(()) => crate::note(&format!(
                "browser-session: the door at {} opened one session",
                browser::CONTROL
            )),
            Err(error) => {
                crate::note(&format!(
                    "browser-session: {error}; falling back to the console browser view"
                ));
                open_fragment(NEW_BROWSER_LINK, target, ui, profile, *zoom);
            }
        },
        // The transcript is a device page, not a console fragment: it opens on the device's own
        // origin like the tray's panel row, whatever the console answer was.
        menu::Action::OpenActivity => open_url(crate::port::activity_url()),
        // The window closes and the tray stays: quitting is its own row, so closing the console
        // never leaves a machine with a running process and no visible way back.
        menu::Action::CloseWindow => close_window(ui),
        menu::Action::Reload => {
            // A window that does not exist is built by the same path as Open console, and its first
            // load is already a fresh page; only a live view has something to reload.
            if ui.is_none() {
                open_console(target, ui, profile, *zoom, None);
            } else if let Some(ui) = ui.as_ref() {
                match ui.view.reload() {
                    Ok(()) => crate::note("reloaded the window"),
                    Err(error) => crate::note(&format!("cannot reload the window: {error}")),
                }
            }
        }
        menu::Action::ZoomIn => {
            *zoom = stepped_zoom(*zoom, ZOOM_STEP);
            zoom_window(target, ui, profile, *zoom);
        }
        menu::Action::ZoomOut => {
            *zoom = stepped_zoom(*zoom, -ZOOM_STEP);
            zoom_window(target, ui, profile, *zoom);
        }
        menu::Action::ZoomReset => {
            *zoom = 1.0;
            zoom_window(target, ui, profile, *zoom);
        }
        menu::Action::ToggleDevTools => {
            open_console(target, ui, profile, *zoom, None);
            if let Some(ui) = ui.as_ref() {
                // WebView2 has no close verb and its `is_devtools_open` cannot see the window, so
                // the only honest action on this platform is open-and-focus: a second click brings
                // the inspector forward rather than claiming a close that cannot happen.
                ui.view.open_devtools();
                crate::note("opened the developer tools");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu;

    #[test]
    fn every_menu_item_carries_the_id_its_handler_matches() {
        let (console, panel, update, copy, diagnostics, about, logs, quit) = menu_items();
        assert_eq!(console.id().as_ref(), OPEN_CONSOLE);
        assert_eq!(panel.id().as_ref(), OPEN_PANEL);
        assert_eq!(update.id().as_ref(), UPDATE_STATUS);
        assert_eq!(copy.id().as_ref(), COPY_PANEL);
        assert_eq!(diagnostics.id().as_ref(), COPY_DIAGNOSTICS);
        assert_eq!(about.id().as_ref(), ABOUT);
        assert_eq!(logs.id().as_ref(), OPEN_LOGS);
        assert_eq!(quit.id().as_ref(), QUIT);
    }

    /// **THE TRAY IS BUILT FROM THE MODEL, NOT FROM A SECOND LIST.** Every model row must become one
    /// item with that row's id and label; a row the build path missed would be a chord with no
    /// button. The model itself is portable and tested where no tray exists; this test is with the
    /// Windows tests because a `MenuItem` needs the Win32 menu machinery (a headless Linux job
    /// cannot build one, and this is the documented limitation rather than a fake render).
    #[test]
    fn the_tray_menu_carries_every_model_row() {
        let items = model_menu_items();
        let rows: Vec<&menu::Row> = menu::sections()
            .iter()
            .flat_map(|section| section.rows.iter())
            .collect();
        assert_eq!(items.len(), rows.len(), "one item per model row");
        for (item, row) in items.iter().zip(rows.iter()) {
            assert_eq!(item.id().as_ref(), row.id, "{} has its own id", row.id);
            assert_eq!(item.text(), row.label, "{} has its own label", row.id);
        }
        // The six chords parse in muda; a failed parse would have logged and left the row without
        // one, which is the defect the tray test exists to catch.
        for row in rows {
            if let Some(text) = row.accelerator {
                assert!(
                    text.parse::<Accelerator>().is_ok(),
                    "{} has an unparseable chord",
                    row.id
                );
            }
        }
    }

    /// **EVERY MODEL ACTION COMPILES INTO A DISPATCH.** `perform` matches `menu::Action` with no
    /// wildcard arm, so adding a variant is a compile error until it has a behaviour. This test
    /// compiles the same exhaustive shape over every action the tray can raise, so a row cannot name
    /// an action the shell does not know how to run.
    #[test]
    fn every_action_compiles() {
        let actions: Vec<menu::Action> = menu::sections()
            .iter()
            .flat_map(|section| section.rows.iter())
            .map(|row| row.action)
            .collect();
        assert_eq!(actions.len(), 11, "eleven model rows, one action each");
        for action in actions {
            let label = match action {
                menu::Action::NewTerminal => "new terminal",
                menu::Action::NewSsh => "new ssh",
                menu::Action::NewSerial => "new serial",
                menu::Action::NewBrowser => "new browser",
                menu::Action::CloseWindow => "close window",
                menu::Action::Reload => "reload",
                menu::Action::ZoomIn => "zoom in",
                menu::Action::ZoomOut => "zoom out",
                menu::Action::ZoomReset => "reset zoom",
                menu::Action::ToggleDevTools => "toggle devtools",
                menu::Action::OpenActivity => "open transcript",
            };
            assert!(!label.is_empty(), "every action names a behaviour");
        }
    }

    /// A tray row is not a reason to panic in release: a chord muda cannot read is dropped and the
    /// row remains, enabled and unaccelerated.
    #[test]
    fn a_row_whose_chord_does_not_parse_still_builds() {
        let row = menu::Row {
            id: "test-row",
            label: "Test row",
            accelerator: Some("not+a+chord"),
            action: menu::Action::Reload,
        };
        let item = menu_item(&row);
        assert_eq!(item.id().as_ref(), "test-row");
        assert_eq!(item.text(), "Test row");
        // The chord may be lost; the button may not be. A row disabled by its own accelerator is
        // the tray losing a feature to a typo in a string.
        assert!(item.is_enabled());
    }

    /// **THE TWO ID SPACES ARE ONE NAMESPACE AT THE EVENT HANDLER.** The model is looked up first,
    /// so a product id that also named a model row would silently perform the model's action and
    /// the product's arm would be dead. The eight product ids and the ten model ids must be
    /// disjoint.
    #[test]
    fn the_product_ids_and_the_model_ids_do_not_collide() {
        let (console, panel, update, copy, diagnostics, about, logs, quit) = menu_items();
        let product = [
            console.id().as_ref(),
            panel.id().as_ref(),
            update.id().as_ref(),
            copy.id().as_ref(),
            diagnostics.id().as_ref(),
            about.id().as_ref(),
            logs.id().as_ref(),
            quit.id().as_ref(),
        ];
        for id in product {
            assert!(
                menu::row(id).is_none(),
                "{id} is both a product id and a model id"
            );
        }
    }
}

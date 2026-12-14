//! What the command line asks this process to be.
//!
//! Split out of `app.rs`: the mode enum and the argument parser that picks one. The parent
//! re-exports both for `main.rs`, so the public surface (`app::Mode`, `app::mode_from_args`)
//! does not move.

/// What the command line asks this process to be.
///
/// The full tray is the default and the only mode that owns an icon. `--check-window` is the
/// diagnostic that answers through the exit code; `--panel` is the supported window-only fallback,
/// with no tray, helper, first-run, geometry or reconnect task; `--browser-session` asks the
/// existing 9444 door for one browser session, with no tray and no mutex, and answers on the exit
/// code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Tray,
    CheckWindow,
    Fallback,
    /// `--browser-session`: one `POST` to the Electron host's loopback door.
    BrowserSession,
}

/// Which [`Mode`] `args` asks for. Unknown arguments (the program path included) are ignored.
///
/// `--check-window` wins when it is present at all: it is the diagnostic that must always answer on
/// the exit code, so it is decided before any other flag. `--browser-session` is a valueless
/// one-shot: it asks the 9444 door for one session and exits.
pub fn mode_from_args<I, S>(args: I) -> Mode
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let arguments: Vec<String> = args
        .into_iter()
        .map(|argument| argument.as_ref().to_owned())
        .collect();
    if arguments
        .iter()
        .any(|argument| argument == "--check-window")
    {
        return Mode::CheckWindow;
    }
    let mut mode = Mode::Tray;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--panel" => {
                if matches!(mode, Mode::Tray) {
                    mode = Mode::Fallback;
                }
                index += 1;
            }
            "--browser-session" => {
                mode = Mode::BrowserSession;
                index += 1;
            }
            _ => index += 1,
        }
    }
    mode
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **THERE IS ONE SUPPORTED FALLBACK, AND IT IS A WINDOW.** `--panel` selects the window-only
    /// mode and never the tray: a second tray would be a second automatic surface.
    #[test]
    fn the_fallback_mode_is_a_window_only_local_page() {
        assert_eq!(
            mode_from_args(["x", "--panel"]),
            Mode::Fallback,
            "the fallback flag is the window-only mode"
        );
        assert_eq!(
            mode_from_args(["x", "--check-window"]),
            Mode::CheckWindow,
            "the diagnostic keeps its own mode"
        );
        assert_eq!(
            mode_from_args(["x"]),
            Mode::Tray,
            "no flag is the full tray, as before"
        );
        assert_eq!(
            mode_from_args(["--show"]),
            Mode::Tray,
            "an unknown flag is not a mode"
        );
    }

    /// **`--browser-session` IS A VALUELESS ONE-SHOT.** It asks the 9444 door for one session and
    /// must not fall through to a tray or take the next argument as a value; `--check-window` keeps
    /// its exit-code precedence when the diagnostic is combined with it.
    #[test]
    fn the_browser_session_mode_is_one_shot() {
        assert_eq!(
            mode_from_args(["x", "--browser-session"]),
            Mode::BrowserSession,
            "the browser-session flag is its own mode"
        );
        assert_eq!(
            mode_from_args(["--browser-session", "--panel"]),
            Mode::BrowserSession,
            "the door is not downgraded to the window-only fallback"
        );
        assert_eq!(
            mode_from_args(["--check-window", "--browser-session"]),
            Mode::CheckWindow,
            "check-window still wins the exit-code answer"
        );
        assert_eq!(
            mode_from_args(["x"]),
            Mode::Tray,
            "a plain launch is still the tray"
        );
    }
}

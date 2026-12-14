use super::*;

/// **THE TERMINAL'S CANVAS IS THE SHEET, EVEN WITHOUT THE SHEET.** The page reads `--term-canvas`,
/// but a page rendered on its own must still be the device surface: the script's hard-coded fallbacks are the
/// light palette's values, not the previous warm palette.
#[test]
fn the_panel_terminal_canvas_is_the_sheet() {
    let js = include_str!("../../../assets/panel-terminal.js");
    assert!(
        js.contains(r##"token("--term-canvas", token("--surface", "#ffffff"))"##),
        "the canvas falls back to the sheet: {js}"
    );
    assert!(
        !js.contains("#fbf9f4"),
        "the terminal's fallback canvas is not the previous warm paper: {js}"
    );
    for (token, value) in [
        ("--ink", "#22312c"),
        ("--accent", "#335f51"),
        ("--term-selection", "rgba(51,95,81,.18)"),
    ] {
        let read = format!(r#"token("{token}", "{value}")"#);
        assert!(
            js.contains(&read),
            "the {token} fallback is the the device surface value: {js}"
        );
    }
    assert!(
        js.contains("getComputedStyle(document.documentElement)"),
        "the theme still reads the page's tokens: {js}"
    );
    assert!(
        js.contains("getComputedStyle(document.body)"),
        "the S5 light/dark tokens live on body, not :root: {js}"
    );
    assert!(
        !js.contains("#a855f7") && !js.contains("#0891b2"),
        "the hardcoded sub-4.5 brights are gone: {js}"
    );
}

/// A failed poll or keystroke used to be retried/swallowed behind a "live" label forever.
/// The pane now stops after a bounded number of failures, states the reason, and offers Reconnect.
#[test]
fn the_panel_terminal_surfaces_connection_loss_and_offers_reconnect() {
    let js = include_str!("../../../assets/panel-terminal.js");
    assert!(
        js.contains("disconnected: ${reason} · Reconnect to resume"),
        "a lost poll connection is stated, not hidden: {js}"
    );
    assert!(
        js.contains("keystroke not delivered: ${reason}"),
        "a failed write is surfaced instead of swallowed: {js}"
    );
    assert!(
        js.contains("const POLL_RETRY_LIMIT = 3"),
        "the poll retry is bounded: {js}"
    );
    assert!(
        js.contains("generation === loopGeneration"),
        "Reconnect replaces the old read loop: {js}"
    );
    assert!(
        js.contains(r#"document.getElementById("term-reconnect")"#),
        "the Reconnect control is wired: {js}"
    );
    assert!(
        js.contains("}, true).catch((error) => {"),
        "the write is checked for an HTTP error instead of being swallowed: {js}"
    );
}

/// P0: the light terminal used to paint the dark root palette on a forced-white canvas
/// (green 1.54:1). Every ANSI role is now an S5 body token with >=4.5:1 on that canvas,
/// and the four dead `.xterm-foreground-*` selectors became real `.xterm-fg-N` rules.
#[test]
fn light_terminal_ansi_is_aa_on_white_and_matches_xterm_classes() {
    let css = FINAL_S5;
    let light = css
        .split("body.local-workspace {")
        .nth(1)
        .expect("the light body scope")
        .split('}')
        .next()
        .unwrap();
    let value = |name: &str| -> String {
        light
            .split(';')
            .map(|decl| {
                let decl = decl.trim();
                if decl.starts_with("/*") {
                    decl.split("*/").last().unwrap_or("").trim()
                } else {
                    decl
                }
            })
            .find_map(|decl| {
                decl.strip_prefix(&format!("{name}:"))
                    .map(str::trim)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| panic!("light S5 declares {name}: {light}"))
    };
    for (name, role) in [
        ("--ink", "black"),
        ("--term-red", "red"),
        ("--term-green", "green"),
        ("--term-yellow", "yellow"),
        ("--term-blue", "blue"),
        ("--term-magenta", "magenta"),
        ("--term-cyan", "cyan"),
        ("--muted", "white"),
        ("--term-bright-black", "bright black"),
        ("--term-bright-red", "bright red"),
        ("--term-bright-green", "bright green"),
        ("--term-bright-yellow", "bright yellow"),
        ("--term-bright-blue", "bright blue"),
        ("--term-bright-magenta", "bright magenta"),
        ("--term-bright-cyan", "bright cyan"),
        ("--term-bright-white", "bright white"),
    ] {
        let ratio = contrast_ratio(&value(name), "#ffffff");
        assert!(
            ratio >= 4.5,
            "{role} ({name}) must reach AA on the white canvas: {ratio:.2}:1"
        );
    }
    let faint = contrast_ratio(&value("--faint"), "#ffffff");
    assert!(
        faint >= 4.5,
        "the documented S5 faint adaptation must reach AA: {faint:.2}:1"
    );
    assert!(!css.contains("--faint:#8b8b90"), "the 3.39:1 faint is gone");
    assert!(
        css.contains("--term-magenta:#d2a8ff") && css.contains("--term-bright-cyan:#22d3ee"),
        "dark mode keeps its own AA palette"
    );
    for n in 1..=15 {
        assert!(
            css.contains(&format!(".final-live .xterm .xterm-fg-{n} {{")),
            "xterm's DOM renderer emits xterm-fg-{n}"
        );
    }
    assert!(
        !css.contains("xterm-foreground-"),
        "the selectors that matched nothing are removed"
    );
}

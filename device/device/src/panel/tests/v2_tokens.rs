use super::*;

#[test]
fn the_panel_has_no_theme_control() {
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        !html.contains(r#"id="theme""#),
        "the panel offers no theme toggle"
    );
    assert!(
        !html.contains("summrise-theme"),
        "the panel stores no theme choice"
    );
    assert!(
        !html.contains("data-theme"),
        "the panel declares no theme attribute"
    );
}

/// V2 is a token override, not a second stylesheet: it must be the last thing in the cascade and
/// must keep the shared sheet's reduced-motion escape hatch. The blue alternative is documented
/// as a token swap, so changing the accent never means editing component rules.
#[test]
fn the_v2_tokens_are_the_last_word_in_the_sheet() {
    let css = style_sheet();
    assert!(
        css.contains(MACOS_V2_LAYOUT)
            && css.find(MACOS_V2_LAYOUT).unwrap() < css.find(FINAL_S5).unwrap(),
        "the final S5 layer is the last rule set in the sheet"
    );
    let v2_at = css.find(MACOS_V2).expect("the visual override is present");
    let layout_at = css
        .find(MACOS_V2_LAYOUT)
        .expect("the layout override is present");
    assert!(
        v2_at < layout_at,
        "layout follows the V2 tokens in the cascade"
    );
    assert_eq!(css.matches(MACOS_V2).count(), 1, "V2 is injected once");
    assert_eq!(
        css.matches(MACOS_V2_LAYOUT).count(),
        1,
        "the layout is injected once"
    );
    assert!(css.contains("@media (prefers-reduced-motion:reduce)"));
    for token in [
        "-apple-system,BlinkMacSystemFont,\"SF Pro Text\",\"Segoe UI Variable\",system-ui",
        "--fs-base:13px",
        "--lh-body:1.38",
        "--accent:#b4451f",
        "--faint:#6f6f74",
        "--dur-interaction:150ms",
        "#0062cc",
    ] {
        assert!(MACOS_V2.contains(token), "{token} is the V2 language");
    }
}

/// The measured pairs behind the visual language: a frosted 232px rail with a warm selection,
/// 10px cards with a double shadow, 26px segmented cells, a recessed dark terminal with an icon
/// empty state, semantic outcome chips, and a dark token swap. The narrow strip is one row and
/// the AI activity stays above Live view in DOM order — no `order` reversal to desync reading.
#[test]
fn the_v2_shell_and_dark_tokens_keep_their_measured_pairs() {
    for pair in [
        "grid-template-columns:232px minmax(0,1fr)",
        "backdrop-filter:saturate(180%) blur(20px)",
        "--sidebar-selected:#f4e6df",
        "border-radius:10px; background:var(--panel); box-shadow:var(--shadow)",
        "--shadow:0 1px 2px rgba(0,0,0,.05),0 8px 18px -12px rgba(0,0,0,.10)",
        "min-height:var(--control-h)",
        "--term-canvas:#1e1f22",
        "--term-ink:#d4d4d4",
        "term-empty-label::before",
        "--ok-soft:#e7f5ec",
        "--warn-soft:#fdf3e0",
        "--danger-soft:#fdecea",
        "@media (prefers-color-scheme: dark)",
        "--accent:#ff9d73",
        "--faint:#98989f",
        "--term-canvas:#161618",
        "position:sticky; top:0",
        "flex-wrap:nowrap; overflow-x:auto",
        "height:190px !important",
        ".hero h1 { margin-top:3px; font-size:23px; }",
    ] {
        assert!(MACOS_V2.contains(pair), "{pair} is in the V2 language");
    }
    assert!(
        !MACOS_V2.contains("height:230px"),
        "the empty terminal is no longer 230px tall"
    );
    assert!(
        !MACOS_V2.contains("order:-1"),
        "visual order never diverges from the DOM"
    );
    let html = page(&facts(), Some("machine"), "test-boot").into_string();
    for hook in [
        "id=\"workspace-events\"",
        "id=\"workspace-event-list\"",
        "id=\"live-tabs\"",
        "role=\"tablist\"",
        "id=\"term-host\"",
        "class=\"term-empty\"",
        "id=\"follow-current\"",
        "aria-live=\"polite\"",
    ] {
        assert!(
            html.contains(hook),
            "{hook} is preserved for the browser script"
        );
    }
    let activity = html.find("id=\"workspace-events\"").expect("activity pane");
    let live = html.find("aria-label=\"Live view\"").expect("live pane");
    assert!(
        activity < live,
        "AI activity precedes Live view in the document"
    );
}

/// WCAG 2.1 relative luminance and contrast ratio for two opaque sRGB hex colours.
pub(crate) fn contrast_ratio(foreground: &str, background: &str) -> f64 {
    fn luminance(color: &str) -> f64 {
        let hex = if color.len() == 4 && color.starts_with('#') {
            format!(
                "#{0}{0}{1}{1}{2}{2}",
                &color[1..2],
                &color[2..3],
                &color[3..4]
            )
        } else {
            color.to_owned()
        };
        assert!(
            hex.starts_with('#') && hex.len() == 7,
            "opaque hex colour: {hex}"
        );
        let channel = |at: usize| {
            let value = u8::from_str_radix(&hex[at..at + 2], 16).expect("hex byte") as f64 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
    }
    let (fg, bg) = (luminance(foreground), luminance(background));
    (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
}

/// The dark scheme's `:root`, found after the light one in the same sheet.
fn dark_root(css: &str) -> &str {
    let at = css
        .find("@media (prefers-color-scheme: dark)")
        .expect("the sheet swaps tokens for dark mode");
    let open = css[at..].find(":root {").expect("the dark root") + at;
    let close = css[open..].find('}').expect("the dark root closes") + open;
    &css[open..=close]
}

fn token<'a>(root: &'a str, name: &str) -> &'a str {
    root.split(';')
        .find_map(|decl| decl.trim().strip_prefix(&format!("{name}:")).map(str::trim))
        .unwrap_or_else(|| panic!("{root} declares {name}"))
}

/// The 390px browser gate measures every visible text and control: metadata starts at 12px,
/// key text at 13px, controls at 32px, and text at 4.5:1. V2's compact rhythm shipped 11px
/// metadata, 12px key text, 26-30px controls, muted tabs at 4.26:1 on the segmented track,
/// and a zero-sized navigation icon that broke DOM measurement. Keep the compact design while
/// meeting those floors instead of relaxing the gate.
#[test]
fn v2_compact_rhythm_still_meets_text_control_and_contrast_floors() {
    let light = rule(MACOS_V2, ":root");
    assert_eq!(token(light, "--control-h"), "32px");
    let muted = token(light, "--muted");
    let track = token(light, "--segment-track");
    let ratio = contrast_ratio(muted, track);
    assert!(
            ratio >= 4.5,
            "unselected live tabs must reach 4.5:1 on the segmented track: {muted} on {track} = {ratio:.2}"
        );
    for rule_text in MACOS_V2.split('}') {
        // The aria-hidden nav glyph is decoration: the browser helper skips it by design.
        if rule_text.contains(".local-nav-icon") {
            continue;
        }
        for declaration in rule_text.split(';') {
            let declaration = declaration.trim();
            if let Some(size) = declaration.strip_prefix("font-size:") {
                assert!(
                    size != "0" && !size.starts_with("11px") && !size.starts_with("11.5px"),
                    "V2 hid text with a sub-12px font: {declaration}"
                );
            }
            if let Some(height) = declaration.strip_prefix("min-height:") {
                assert!(
                    !["26px", "28px", "30px"].contains(&height),
                    "V2 control below the 32px touch floor: {declaration}"
                );
            }
        }
    }
    assert!(
        !MACOS_V2.contains(".workspace-activity .workspace-session-form label { display:none; }"),
        "the Activity filter label must stay visible so the select keeps its accessible name"
    );
    assert!(
        rule(MACOS_V2, ".workspace-counts-caption").contains("font-size:13px"),
        "the bounded-window caption is key text, not 12px metadata"
    );
}

/// The dark unselected live-tab label was `#a1a1a6` on `--panel-2 #3a3a3c` = 4.41:1, below AA
/// for 13px text. `--muted` is now `#a8a8ad`: 4.79:1 on `--panel-2`, and it clears AA on the
/// other dark surfaces it paints on too.
#[test]
fn dark_muted_text_clears_aa_on_every_recessed_surface() {
    let dark = dark_root(MACOS_V2);
    let muted = token(dark, "--muted");
    assert_eq!(muted, "#a8a8ad", "the documented dark muted value");
    for surface in ["--panel", "--panel-2", "--panel-3"] {
        let bg = token(dark, surface);
        let ratio = contrast_ratio(muted, bg);
        assert!(
            ratio >= 4.5,
            "--muted {muted} on {surface} {bg} = {ratio:.2}:1, below the AA floor"
        );
    }
    // The workspace sheet paints the unselected tab label: muted text on the panel-2 track.
    let track = rule(panel_workspace::WORKSPACE_COMPONENTS, "#live-tabs");
    assert!(
        track.contains("background:var(--panel-2)"),
        "the tab track is panel-2"
    );
    let tab = rule(panel_workspace::WORKSPACE_COMPONENTS, ".live-tab");
    assert!(
        tab.contains("color:var(--muted)"),
        "the unselected tab label is muted"
    );
    // FINAL_S5 is appended last and re-declares the dark palette on body.local-workspace, so
    // that scope must carry the same value or the cascade would restore the failing pair.
    let dark_s5 = FINAL_S5
        .split("@media (prefers-color-scheme: dark)")
        .nth(1)
        .expect("the S5 sheet restores dark tokens");
    assert_eq!(
        token(rule(dark_s5, "body.local-workspace"), "--muted"),
        muted
    );
}

/// **THE DARK CTA WAS WHITE ON #ff9d73 — 2.03:1, AN AA FAILURE.** Every filled accent button
/// takes its text from `--accent-fg`, which is dark ink in dark mode and white in light.
#[test]
fn filled_accent_buttons_meet_aa_contrast_in_both_schemes() {
    let (light, dark) = (rule(MACOS_V2, ":root"), dark_root(MACOS_V2));
    for (root, solid, fg) in [(light, "#b4451f", "#fff"), (dark, "#ff9d73", "#2c2c2e")] {
        assert_eq!(token(root, "--accent-solid"), solid);
        assert_eq!(token(root, "--accent-fg"), fg);
        let ratio = contrast_ratio(fg, solid);
        assert!(
            ratio >= 4.5,
            "{fg} on {solid} measures {ratio:.2}:1, below the AA 4.5:1 floor"
        );
    }
    for (root, hover) in [(light, "#9b3a18"), (dark, "#ffb28e")] {
        let fg = token(root, "--accent-fg");
        assert_eq!(token(root, "--accent-hover"), hover);
        assert!(
            contrast_ratio(fg, hover) >= 4.5,
            "the hover fill {hover} with {fg} must stay AA"
        );
    }
    for css in [COMPONENTS, MACOS_V2, panel_workspace::WORKSPACE_COMPONENTS] {
        for group in css.split('}') {
            if group.contains("background: var(--accent-solid)")
                || group.contains("background:var(--accent-solid)")
                || group.contains("background: var(--accent-hover)")
                || group.contains("background:var(--accent-hover)")
            {
                assert!(
                    !group.contains("color:#fff")
                        && !group.contains("color: #fff")
                        && !group.contains("color:white"),
                    "no filled accent button hard-codes white text: {group}"
                );
            }
        }
    }
    for filled in [
        rule(COMPONENTS, ".button.primary, form button, .btn-primary"),
        rule(MACOS_V2, ".button.primary"),
        rule(
            panel_workspace::WORKSPACE_COMPONENTS,
            ".workspace-session-form button",
        ),
        rule(panel_workspace::WORKSPACE_COMPONENTS, "#browser-navigate"),
        rule(panel_workspace::WORKSPACE_COMPONENTS, "#files-retry"),
    ] {
        assert!(
            filled.contains("var(--accent-fg)"),
            "every filled accent button reads --accent-fg: {filled}"
        );
    }
}

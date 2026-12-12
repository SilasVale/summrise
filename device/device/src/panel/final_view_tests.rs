use super::tests::{contrast_ratio, facts, rule, visible_page};
use super::*;
use serde_json::json;

fn empty_facts() -> PanelFacts {
    PanelFacts {
        version: "0.1.0".to_owned(),
        channel: "stable".to_owned(),
        sha256: String::new(),
        pid: 4242,
        data_dir: "/tmp/panel-design-data".to_owned(),
        mcp_endpoint: "http://127.0.0.1:18090/mcp".to_owned(),
        token_file: "/tmp/panel-design-data/token".to_owned(),
        token_command: "cat \"/tmp/panel-design-data/token\"".to_owned(),
        state: Some(
            json!({ "lastVerdict": { "outcome": "ok", "detail": "unclaimed start", "ts": "2026-12-03T00:00:00Z" }, "repairOffset": 0 }),
        ),
        events: vec![],
        audit: Some(vec![]),
        audit_truncated: false,
        console_attempt: None,
        console_url: None,
        sessions: vec![],
        txns: vec![],
        panel_token: "srm_test".to_owned(),
    }
}

#[test]
fn four_views_are_server_selected_and_legacy_names_resolve() {
    // The four first-class destinations are Overview, Activity (a preset of the same feed),
    // Terminal and Machine. Legacy names still resolve to the documented pane, never to a
    // second nav destination; unknown names land on Overview.
    assert_eq!(final_view(None), "overview");
    assert_eq!(final_view(Some("overview")), "overview");
    assert_eq!(final_view(Some("activity")), "activity");
    assert_eq!(final_view(Some("activity-all")), "activity");
    assert_eq!(final_view(Some("work")), "work");
    assert_eq!(final_view(Some("history")), "work");
    assert_eq!(final_view(Some("live")), "live");
    assert_eq!(final_view(Some("terminal")), "live");
    assert_eq!(final_view(Some("machine")), "machine");
    assert_eq!(final_view(Some("machine-details")), "machine");
    assert_eq!(final_view(Some("settings")), "machine");
    assert_eq!(final_view(Some("nonsense")), "overview");
    for view in ["overview", "activity", "live", "machine"] {
        let html = page_with_view(&empty_facts(), None, Some(view), "test-boot").into_string();
        assert!(
            html.contains(&format!("data-machine-view=\"{view}\"")),
            "{view} is a rail destination"
        );
        let pane = format!("class=\"final-view\" data-view-pane=\"{view}\"");
        assert!(html.contains(&pane), "{view} pane is always in the DOM");
        // The nav and the phone bar each mark exactly one destination on every view. Count
        // inside the body: the head carries the stylesheet, whose selectors name these tokens.
        let body = html.split_once("<body").unwrap().1;
        assert_eq!(
            body.matches("aria-current=\"page\"").count(),
            2,
            "one current per rendered route nav surface"
        );
        assert_eq!(
            body.matches("data-active-view=\"true\"").count(),
            1,
            "one active phone-bar destination"
        );
    }
    // `?session=` still selects a terminal session and is preserved on every view link.
    let html =
        page_with_view(&empty_facts(), Some("session-1"), Some("live"), "test-boot").into_string();
    assert!(
        html.contains("session=session-1"),
        "legacy session survived"
    );
}

#[test]
fn primary_views_never_leak_developer_facts() {
    let facts = empty_facts();
    // All four panes stay in the SSR DOM; raw audit keys are gone from product copy, and the
    // one functional developer path (the token read command) stays inside the machine pane.
    let html = page_with_view(&facts, None, Some("overview"), "test-boot").into_string();
    let visible = visible_page(&html);
    let machine_at = visible.find("data-view-pane=\"machine\"").unwrap();
    for leak in ["pid 4242", "lastVerdict", "repairOffset"] {
        assert!(
            !visible.contains(leak),
            "{leak} must not be product-visible"
        );
    }
    let cat_at = visible
        .find("cat &quot;")
        .expect("the token read command stays in Machine details");
    assert!(
        cat_at > machine_at,
        "the token command leaked outside Machine details"
    );
    if let Some(at) = visible.find("unverified") {
        assert!(
            at > machine_at,
            "the unsigned digest stays in Machine details"
        );
    }
    assert!(html.contains("id=\"machine-diagnostics\""));
}

#[test]
fn overview_has_one_primary_call_to_action() {
    let html = page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
    // One primary action in the empty-state card, not the retired "Open Live view" copy.
    assert_eq!(html.matches("Open Terminal").count(), 1, "no duplicate CTA");
    // One status strip and two real attention rows, not a second status line or action list.
    assert!(html.contains("Needs your attention"));
    assert!(html.contains("ops-status"));
    assert!(!html.contains("Action items"));
    assert!(html.contains("What's running now"));
    assert!(html.contains("No call has been recorded on this machine yet."));
    assert_eq!(html.matches("<h1").count(), 1);
}

#[test]
fn terminal_uses_the_approved_labels_and_disabled_attach() {
    let html = page_with_view(&empty_facts(), None, Some("live"), "test-boot").into_string();
    for label in [
        "New terminal",
        "Attach session",
        "Open serial…",
        "id=\"terminal-sessions\"",
        "id=\"term-reconnect\"",
    ] {
        assert!(html.contains(label), "{label}");
    }
    assert!(html.contains("id=\"term-attach\" class=\"btn-secondary\" type=\"button\" disabled"));
    assert!(html.contains("No pty or serial session is attached."));
    assert!(
        !html.contains("id=\"nav-copy\""),
        "the Live view has no sidebar copy action"
    );
}

#[test]
fn sidebar_is_flat_and_machine_card_is_not_a_link() {
    let html = page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
    // One flat rail: four real destinations, one current route, no second "Workspace views"
    // nav and no machine identity card pretending to be a link.
    let aside = html
        .split("<aside class=\"local-sidebar\"")
        .nth(1)
        .expect("the single flat sidebar")
        .split("</aside>")
        .next()
        .unwrap();
    assert_eq!(aside.matches("data-machine-view=\"").count(), 4);
    assert_eq!(aside.matches("aria-current=\"page\"").count(), 1);
    for (view, href) in [
        ("overview", "href=\"/panel\""),
        ("activity", "href=\"/activity\""),
        ("live", "href=\"/panel?view=live\""),
        ("machine", "href=\"/panel?view=machine#machine-details\""),
    ] {
        assert!(
            aside.contains(href),
            "{view} is a sibling destination with its real route"
        );
        assert!(aside.contains(&format!("data-machine-view=\"{view}\"")));
    }
    assert!(!html.contains("aria-label=\"Workspace views\""));
    assert!(!html.contains("class=\"final-machine-card\""));
    assert!(!aside.contains("data-machine-view=\"this-machine\""));
    // Machine details is reached from the rail/phone bar, not a card: the one phone bar is
    // still present and carries the same four destinations with one active selection.
    let bar = html
        .split("class=\"local-tabbar\"")
        .nth(1)
        .expect("mobile four-tab bar exists")
        .split("</nav>")
        .next()
        .unwrap();
    assert_eq!(bar.matches("data-machine-view=\"").count(), 4);
    assert_eq!(bar.matches("data-active-view=\"true\"").count(), 1);
    assert_eq!(bar.matches("aria-current=\"page\"").count(), 0);
}

#[test]
fn s5_is_light_first_and_dark_only_follows_the_system() {
    let css = style_sheet();
    // R2: S5 literals live once at :root; the scoped rules read them, so computed output is
    // unchanged and the light/dark card radius can no longer drift apart.
    assert!(css.contains("--s5-bg:#fff"));
    assert!(css.contains("--s5-card-radius:20px"));
    assert!(css.contains("--s5-shadow:0 8px 30px rgba(17,17,26,.06)"));
    assert!(css.contains("--card-radius:var(--s5-card-radius)"));
    assert!(css.contains("--shadow:var(--s5-shadow)"));
    assert!(css.contains("@media (prefers-color-scheme: dark)"));
    assert!(css.contains("@media (max-width:700px)"));
    assert!(css.contains("min-height:64px") || css.contains("64px + env(safe-area-inset-bottom"));
}

/// The S5 light layer completes the A3 sheet on the device pages: every public name the
/// shipped console overlay re-declares is re-declared here with the same value, after every
/// A3 layer, and scoped to the workspace body. Light only - the block is scoped to
/// `prefers-color-scheme: light`, so it never overrides the dark scheme, and no theme
/// attribute may appear in this layer.
#[test]
fn s5_device_layer_completes_the_palette_after_a3() {
    let css = style_sheet();
    let layer = css
        .find(S5_DEVICE)
        .expect("the S5 device layer is appended");
    for earlier in [
        summrise_ui::TOKENS,
        MACOS_V2,
        MACOS_V2_LAYOUT,
        FINAL_S5,
        OPS_PARITY,
    ] {
        assert!(
            css.find(earlier).expect("the earlier layer") < layer,
            "S5 is appended after every A3 layer"
        );
    }
    // The phone layout layer is deliberately the last rule set in the sheet; S5 is a token
    // layer, so it must not push the phone fix out of that position.
    assert!(
        layer < css.find(FINAL_PHONE_APP_BAR).expect("the phone layer"),
        "the phone fix stays last"
    );
    // Light only: the legacy dark block keeps its own ink on the dark terminal canvas, so
    // the ANSI black/white roles stay readable there.
    assert!(S5_DEVICE.contains("@media (prefers-color-scheme: light)"));
    assert!(!S5_DEVICE.contains("prefers-color-scheme: dark"));
    assert!(!S5_DEVICE.contains("data-theme"));
    let scope = S5_DEVICE
        .split("body.local-workspace {")
        .nth(1)
        .expect("the workspace scope")
        .split("\n}")
        .next()
        .unwrap();
    // The shipped console overlay's 37 declarations: 33 changed, 1 new (--surface-solid)
    // and 3 re-declared unchanged (--accent-fg, --surface, --surface-chip).
    let declared = [
            ("--bg", "#ffffff"),
            ("--surface-solid", "#ffffff"),
            ("--panel", "#ffffff"),
            ("--panel-2", "color-mix(in srgb, var(--ink) 3%, #ffffff)"),
            ("--panel-3", "color-mix(in srgb, var(--ink) 5%, #ffffff)"),
            ("--sidebar", "#ffffff"),
            ("--surface", "var(--panel)"),
            ("--surface-chip", "var(--panel-3)"),
            ("--surface-recessed", "#ffffff"),
            ("--ink", "#1d1d1f"),
            ("--muted", "#6e6e73"),
            ("--faint", "#6e6e73"),
            ("--line", "#ececf0"),
            ("--line-soft", "#ececf0"),
            ("--line-strong", "#8b8b90"),
            ("--accent", "#1d1d1f"),
            ("--accent-solid", "#1d1d1f"),
            ("--accent-hover", "#000000"),
            ("--accent-fg", "#ffffff"),
            ("--accent-soft", "#f2f2f5"),
            ("--accent-on-soft", "#1d1d1f"),
            ("--sidebar-ink", "#1d1d1f"),
            ("--sidebar-muted", "#6e6e73"),
            ("--sidebar-selected", "#ffffff"),
            ("--sidebar-focus", "#1d1d1f"),
            ("--ok", "#1a7138"),
            ("--warn", "#7d5800"),
            ("--danger", "#c0392b"),
            ("--focus-ring", "#1d1d1f"),
            (
                "--shadow",
                "0 8px 30px rgba(17,17,26,.06), 0 2px 8px rgba(17,17,26,.04), inset 0 1px 0 rgba(255,255,255,.9)",
            ),
            ("--shadow-pop", "var(--shadow)"),
            ("--shadow-2", "var(--shadow)"),
            ("--elev-2", "var(--shadow)"),
            ("--radius", "20px"),
            ("--term-canvas", "#ffffff"),
            ("--term-selection", "rgba(11,98,196,.14)"),
            ("--scrim", "color-mix(in srgb, #1d1d1f 36%, transparent)"),
        ];
    assert_eq!(
        declared.len(),
        37,
        "the layer is the shipped overlay, not a new mapping"
    );
    for (name, value) in declared {
        assert!(
            scope.contains(&format!("{name}:{value}")),
            "{name} is S5's {value}: {scope}"
        );
        assert_eq!(
            scope.matches(&format!("{name}:")).count(),
            1,
            "{name} is declared once"
        );
    }
    // Every text pair the layer paints reads at AA on its white ground, and the control
    // boundary keeps the 3:1 non-text floor the base sheet's #d9d9de missed.
    for (name, value) in [
        ("--ink", "#1d1d1f"),
        ("--muted", "#6e6e73"),
        ("--faint", "#6e6e73"),
        ("--ok", "#1a7138"),
        ("--warn", "#7d5800"),
        ("--danger", "#c0392b"),
    ] {
        let ratio = contrast_ratio(value, "#ffffff");
        assert!(ratio >= 4.5, "{name} must reach AA on white: {ratio:.2}:1");
    }
    // The control boundary is painted on white and, for the secondary button's hover, on
    // the --accent-soft wash; both keep WCAG's 3:1 non-text floor (#8b8b90 is 3.39 / 3.03).
    assert!(contrast_ratio("#8b8b90", "#ffffff") >= 3.0);
    assert!(contrast_ratio("#8b8b90", "#f2f2f5") >= 3.0);
    // The component deltas the token layer cannot express: S5 card elevation, the light
    // terminal canvas and the ink focus ring.
    assert!(css.contains(".local-workspace .card { box-shadow: var(--shadow); }"));
    assert!(css.contains(".local-workspace .term-host { background: var(--term-canvas); }"));
    assert!(css.contains(".local-workspace :focus-visible { outline-color: var(--focus-ring); }"));
    // The light layer's --muted on the A3 segment track is 4.26:1; the tab strip restores its
    // intended --panel-2 ground in the light scheme, where that pair reads 4.78:1.
    let tab_strip = ".local-workspace #live-tabs { background: var(--panel-2); }";
    let light = S5_DEVICE_COMPONENTS
        .split("@media (prefers-color-scheme: light)")
        .nth(1)
        .expect("the live-tabs fix is scoped to the light scheme");
    assert!(
        light.contains(tab_strip),
        "inactive live tabs need the --panel-2 ground in light: {light}"
    );
    let fixed = contrast_ratio("#6e6e73", "#f8f8f8");
    assert!(
        fixed >= 4.5,
        "inactive live tabs must reach AA: {fixed:.2}:1"
    );
    // The dark scheme keeps the #1f1f21 track, where --muted stays well above AA.
    assert!(contrast_ratio("#a1a1a6", "#1f1f21") >= 4.5);
}

/// The empty canvas already carries a "New terminal" action. The toolbar copy must yield to it
/// while the host is empty, so a user never sees two identical primary actions at once.
#[test]
fn polish_p1_live_empty_state_has_one_new_terminal_cta() {
    let html = page_with_view(&empty_facts(), None, Some("live"), "test-boot").into_string();
    assert_eq!(
        html.matches(">New terminal</button>").count(),
        2,
        "both actions exist in the DOM; CSS decides which one is visible"
    );
    let css = style_sheet();
    assert!(
        css.contains(".term-panel-body:has(.term-host:empty) #term-pty { display:none; }"),
        "the toolbar CTA is hidden while the empty-state CTA owns the canvas"
    );
    assert!(
        css.contains(".term-host:empty + .term-empty { display:grid; }"),
        "the empty-state CTA is displayed exactly while the host is empty"
    );
}

#[test]
fn polish_p1_dark_scheme_keeps_the_s5_card_radius() {
    let dark = FINAL_S5
        .split("@media (prefers-color-scheme: dark)")
        .nth(1)
        .expect("the final dark block")
        .split("body.local-workspace {")
        .nth(1)
        .expect("the dark workspace scope")
        .split('}')
        .next()
        .unwrap();
    assert!(
        dark.contains("--card-radius:var(--s5-card-radius)"),
        "dark cards must keep the light 20px radius from the root token: {dark}"
    );
}

/// The primary button paints `--accent-fg` over `--accent-hover` on hover. In dark both were
/// `#f5f5f7`, so the label vanished (1.00:1); the hover fill must stay a fill, not become ink.
#[test]
fn s5_dark_primary_button_hover_keeps_aa_text_contrast() {
    let dark = FINAL_S5
        .split("@media (prefers-color-scheme: dark)")
        .nth(1)
        .expect("the final dark block")
        .split("body.local-workspace {")
        .nth(1)
        .expect("the dark workspace scope")
        .split('}')
        .next()
        .unwrap();
    let token = |name: &str| -> &str {
        dark.split(';')
            .find_map(|decl| decl.trim().strip_prefix(&format!("{name}:")))
            .map(str::trim)
            .unwrap_or_else(|| panic!("dark workspace declares {name}: {dark}"))
    };
    let (fg, hover) = (token("--accent-fg"), token("--accent-hover"));
    let ratio = contrast_ratio(fg, hover);
    assert!(
        ratio >= 4.5,
        "primary button hover text must reach AA: {fg} on {hover} = {ratio:.2}:1"
    );
}

/// The S5 dark layer must author the S5 dark contract's own source tokens instead of
/// inheriting the light `:root` literals: a browser witness measured `--s5-bg` still `#fff`
/// and `.final-card` still carrying the light card inset under
/// `prefers-color-scheme: dark`. `design-system-s5.md` §1 changes only colour and shadow in
/// dark, so the radius stays inherited from the light layer rather than re-authored.
#[test]
fn s5_dark_layer_authors_the_s5_dark_tokens() {
    let dark = FINAL_S5
        .split("@media (prefers-color-scheme: dark)")
        .nth(1)
        .expect("the final dark block")
        .split("body.local-workspace {")
        .nth(1)
        .expect("the dark workspace scope")
        .split('}')
        .next()
        .unwrap();
    // Comments mention token names, so drop them before reading declarations.
    let mut scope = String::new();
    let mut rest = dark;
    while let Some(start) = rest.find("/*") {
        scope.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    scope.push_str(rest);
    let declared = |name: &str| -> String {
        let at = scope
            .find(&format!("{name}:"))
            .unwrap_or_else(|| panic!("{name} is declared in the dark S5 scope: {scope}"));
        scope[at + name.len() + 1..]
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_owned()
    };
    // The contract's dark canvas and hairline, not the light `:root` values.
    assert_eq!(declared("--s5-bg"), "#121214");
    assert_eq!(declared("--s5-line"), "#343438");
    // The card shadow is the dark variant: neutral-black ambient plus the 6% inner highlight.
    let shadow = declared("--s5-shadow");
    assert_eq!(
            shadow,
            "0 8px 30px rgba(0,0,0,.32), 0 2px 8px rgba(0,0,0,.28), inset 0 1px 0 rgba(255,255,255,.06)"
        );
    assert!(
        !shadow.contains("rgba(17,17,26"),
        "the light ambient leaked into dark: {shadow}"
    );
    // `.final-card` paints `--shadow`; in dark it resolves through the dark S5 token.
    assert_eq!(declared("--shadow"), "var(--s5-shadow)");
    // Geometry is not a theme value: it stays inherited from the light layer.
    assert!(
        !scope.contains("--s5-card-radius:"),
        "the dark layer must not re-author geometry"
    );
}

/// S5 owns the dark scheme's geometry and neutral ink: a token the light layer sets must not
/// silently fall back to A3 in dark (10px corners, terracotta selection and sidebar focus).
/// The light layer is the palette source this audit pinned, so it must stay byte-identical.
#[test]
fn s5_dark_layer_keeps_the_light_geometry_and_drops_the_a3_accents() {
    let declared = |sheet: &str, name: &str| -> String {
        let at = sheet
            .find(&format!("{name}:"))
            .unwrap_or_else(|| panic!("{name} is declared in {sheet}"));
        sheet[at + name.len() + 1..]
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_owned()
    };
    let light = S5_DEVICE
        .split("body.local-workspace {")
        .nth(1)
        .expect("the S5 light scope")
        .split("\n}")
        .next()
        .unwrap();
    let dark = FINAL_S5
        .split("@media (prefers-color-scheme: dark)")
        .nth(1)
        .expect("the final dark block")
        .split("body.local-workspace {")
        .nth(1)
        .expect("the dark workspace scope")
        .split('}')
        .next()
        .unwrap();
    // Light keeps the S5 geometry; the terminal selection is the contract's blue ink.
    assert_eq!(declared(light, "--radius"), "20px");
    assert_eq!(declared(light, "--term-selection"), "rgba(11,98,196,.14)");
    assert_eq!(declared(light, "--sidebar-focus"), "#1d1d1f");
    // Dark keeps the same geometry instead of A3's 10px --radius.
    assert_eq!(declared(dark, "--card-radius"), "var(--s5-card-radius)");
    assert_eq!(declared(dark, "--radius"), "var(--s5-card-radius)");
    // The S5 dark contract's values, not A3's: neutral/blue ink, no warm accent.
    assert_eq!(declared(dark, "--term-selection"), "rgba(125,184,255,.22)");
    assert_eq!(declared(dark, "--sidebar-focus"), "#f5f5f7");
    assert_eq!(declared(dark, "--bg"), "#121214");
    assert_eq!(declared(dark, "--panel"), "#1c1c1f");
    assert_eq!(declared(dark, "--line"), "#343438");
    assert_eq!(declared(dark, "--line-strong"), "#48484e");
    assert_eq!(declared(dark, "--faint"), "#8e8e94");
    for (name, value) in [
        ("--term-canvas", "#121214"),
        ("--term-ink", "#f5f5f7"),
        ("--term-muted", "#a1a1a6"),
        ("--term-border", "#343438"),
        ("--term-green", "#5bd68f"),
        ("--term-red", "#ff7a6e"),
        ("--term-blue", "#7db8ff"),
        ("--term-yellow", "#e0b357"),
        ("--ok", "#5bd68f"),
        ("--warn", "#e0b357"),
        ("--danger", "#ff7a6e"),
    ] {
        assert_eq!(declared(dark, name), value, "{name} is the S5 dark value");
    }
    for name in [
        "--accent",
        "--accent-solid",
        "--accent-soft",
        "--focus-ring",
        "--sidebar-focus",
        "--term-selection",
    ] {
        let value = declared(dark, name);
        for a3 in ["#ff9d73", "#ffb28e", "rgba(255,157,115"] {
            assert!(
                !value.contains(a3),
                "{name} keeps the A3 terracotta {a3} in dark: {value}"
            );
        }
    }
}

#[test]
fn polish_p1_disabled_controls_use_explicit_aa_tokens() {
    for scope in [
        FINAL_S5
            .split("body.local-workspace {")
            .nth(1)
            .expect("the light workspace scope")
            .split('}')
            .next()
            .unwrap(),
        FINAL_S5
            .split("@media (prefers-color-scheme: dark)")
            .nth(1)
            .expect("the final dark block")
            .split("body.local-workspace {")
            .nth(1)
            .expect("the dark workspace scope")
            .split('}')
            .next()
            .unwrap(),
    ] {
        let declared = |sheet: &str, name: &str| -> String {
            sheet
                .split(';')
                .find_map(|decl| {
                    decl.trim()
                        .strip_prefix(&format!("{name}:"))
                        .map(str::trim)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| panic!("{name} is declared in {sheet}"))
        };
        let value = |name: &str| -> String {
            let raw = declared(scope, name);
            match raw.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
                Some(root_name) => declared(MACOS_V2, root_name),
                None => raw,
            }
        };
        let (fg, bg) = (value("--disabled-fg"), value("--disabled-bg"));
        let ratio = contrast_ratio(&fg, &bg);
        assert!(
            ratio >= 4.5,
            "disabled text must reach AA: {fg} on {bg} = {ratio:.2}:1"
        );
    }
    assert!(
            COMPONENTS.contains(
                ".btn-tone-danger:disabled, .btn-secondary:disabled, .term-close:disabled { color: var(--disabled-fg); background: var(--disabled-bg)"
            ),
            "disabled controls read the explicit tokens instead of the visible-text faint"
        );
}

#[test]
fn polish_p1_footer_machine_details_hit_area() {
    let link = rule(FINAL_P1, ".statusbar .status-link");
    assert!(link.contains("display:inline-flex"), "{link}");
    assert!(link.contains("min-height:32px"), "{link}");
    assert!(
        !link.contains("font-size:"),
        "the 12px footer text size is inherited, not grown: {link}"
    );
}

#[test]
fn polish_p1_flat_nav_icons_match_the_view_links() {
    let sheets = format!("{FINAL_S5}{FINAL_P1}");
    let dark_at = sheets
        .find("@media (prefers-color-scheme: dark)")
        .expect("the final dark block");
    let dark = &sheets[dark_at..];
    for view in ["overview", "work", "live", "machine"] {
        let selector = format!(r#".local-nav a[data-machine-view="{view}"] .local-nav-icon"#);
        let light_rule = rule(MACOS_V2, &selector);
        assert!(
            light_rule.contains("background-image:url(\"data:image/svg+xml"),
            "{selector} paints an icon: {light_rule}"
        );
        assert!(
            light_rule.contains("stroke-width%3D%271.5%27"),
            "{selector} uses the 1.5px ink stroke: {light_rule}"
        );
        assert!(
            light_rule.contains("stroke-linejoin%3D%27round%27%3E"),
            "{selector} carries a well-formed closing SVG attribute: {light_rule}"
        );
        assert!(
            dark.contains(&selector) && dark.contains("stroke%3D%27%23f5f5f7%27"),
            "dark nav icons use the dark ink token"
        );
    }
    assert!(
        !MACOS_V2.contains("a[href=\"/panel\"] .local-nav-icon"),
        "the pre-flat-nav href selectors are gone"
    );
    let html = page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
    assert!(html.contains("data-machine-view=\"overview\""));
    assert!(html.contains("data-machine-view=\"machine\""));
}

#[test]
fn polish_p1_summary_copy_matches_the_counts_it_renders() {
    // The Overview strip must print the projection's own call count, and the empty-state
    // sentence must appear exactly when that count is zero — never a stale "5" or a
    // contradictory "no call" beside a populated count.
    let expected = panel_workspace::project(&facts(), None, 20, "test-boot")
        .counts
        .calls;
    let populated = page_with_view(&facts(), None, Some("overview"), "test-boot").into_string();
    assert!(
        populated.contains(&format!(">{expected} recorded</p>")),
        "the strip counts the projected calls: {expected}"
    );
    assert_eq!(
        populated.contains("No call has been recorded on this machine yet."),
        expected == 0,
        "the empty-state claim must match the projected count"
    );
    let empty = page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
    assert!(empty.contains("No call has been recorded on this machine yet."));
    let work = page_with_view(&facts(), Some("session-1"), Some("work"), "test-boot").into_string();
    assert!(
        work.contains("Session session-1"),
        "the detail names the selected session: {work}"
    );
    assert!(
        !work.contains("No Session selected"),
        "a selected session must not read as unselected"
    );
}

/// C5: a column header must name its column to a screen reader's table navigation.
#[test]
fn p2_recent_events_headers_declare_column_scope() {
    let html = page_with_view(&empty_facts(), None, Some("machine"), "test-boot").into_string();
    assert!(
        html.contains(r#"<th scope="col">when</th>"#),
        "the time column needs an explicit scope"
    );
    assert!(
        html.contains(r#"<th scope="col">event</th>"#),
        "the event column needs an explicit scope"
    );
    assert!(
        !html.contains("<th>when</th>") && !html.contains("<th>event</th>"),
        "no unscoped header remains"
    );
}

/// C2: a disabled control must say why, not only look disabled.
#[test]
fn p2_disabled_live_controls_explain_why() {
    let empty = page_with_view(&empty_facts(), None, Some("live"), "test-boot").into_string();
    for fragment in [
        r#"id="term-attach-select" disabled aria-describedby="term-attach-reason""#,
        r#"id="term-attach" class="btn-secondary" type="button" disabled aria-describedby="term-attach-reason""#,
        r#"id="term-attach-reason" class="p2-reason""#,
        "No live session to attach. Open a terminal first.",
        r#"id="term-close" class="term-close btn-tone-danger" type="button" disabled aria-describedby="term-close-reason""#,
        r#"id="term-close-reason" class="p2-reason""#,
        "No live session to close.",
    ] {
        assert!(empty.contains(fragment), "{fragment} is missing: {empty}");
    }
    let with_session = page_with_view(&facts(), None, Some("live"), "test-boot").into_string();
    assert!(
        with_session.contains("A live session is available to attach."),
        "the reason must track the enabled state"
    );
    assert!(
        FINAL_P1.contains(".p2-reason") && FINAL_P1.contains("clip:rect(0,0,0,0)"),
        "the reason is available to assistive tech without moving the layout"
    );
}

/// The attach select is in the Live view an operator meets by default, so its label must
/// be visible text: an sr-only hint names the control for assistive tech but gives a sighted
/// user nothing to associate with the select (the a11y gate fails it as `input-label`).
#[test]
fn p2_attach_select_has_a_visible_label() {
    let html = page_with_view(&facts(), None, Some("live"), "test-boot").into_string();
    assert!(
            html.contains(
                r#"<label class="term-attach-label" for="term-attach-select">Choose a live session</label>"#
            ),
            "the attach select needs a visible label: {html}"
        );
    assert!(
        !html.contains(r#"<label class="sr-only" for="term-attach-select">"#),
        "the attach select's label must not be for assistive technology only"
    );
}

/// C3: one token swap must restyle every component; dark must only keep real overrides.
#[test]
fn p2_final_components_read_tokens_not_literals() {
    for selector in [
        r#".final-nav a[aria-current="page"]"#,
        ".final-btn, .local-workspace .final-btn",
        ".final-btn.secondary, .local-workspace .final-btn.secondary",
    ] {
        let rule = rule(FINAL_S5, selector);
        for literal in ["#fff", "#1d1d1f", "#d9d9de"] {
            assert!(
                !rule.contains(literal),
                "{selector} still hard-codes {literal}: {rule}"
            );
        }
    }
    let hover = rule(FINAL_P1, ".final-btn.secondary:hover");
    assert!(
        !hover.contains("#f5f5f7"),
        "the hover fill is a token: {hover}"
    );
    let selected = rule(FINAL_S5, r#".final-nav a[aria-current="page"]"#);
    assert!(selected.contains("background:var(--panel)"), "{selected}");
    assert!(
        selected.contains("border:1px solid var(--ink)"),
        "{selected}"
    );
    let filled = rule(FINAL_S5, ".final-btn, .local-workspace .final-btn");
    assert!(filled.contains("background:var(--ink)"), "{filled}");
    assert!(filled.contains("color:var(--panel)"), "{filled}");
    let secondary = rule(
        FINAL_S5,
        ".final-btn.secondary, .local-workspace .final-btn.secondary",
    );
    assert!(
        secondary.contains("border-color:var(--line-strong)"),
        "{secondary}"
    );
    assert!(hover.contains("var(--accent-soft)"), "{hover}");
    let dark = FINAL_P1
        .split("@media (prefers-color-scheme: dark) {")
        .nth(1)
        .expect("the final dark block")
        .split("\n}")
        .next()
        .expect("the dark block closes");
    for redundant in [
        r#".final-nav a[aria-current="page"]"#,
        ".final-btn.secondary,",
        ".final-stat, .final-card",
    ] {
        assert!(
            !dark.contains(redundant),
            "{redundant} merely restated a token value: {dark}"
        );
    }
    let dark_filled = dark
        .split('}')
        .find(|group| group.contains(".final-btn, .local-workspace .final-btn"))
        .expect("the one dark override that changes paint");
    assert!(
        dark_filled.contains("background:var(--panel-2)"),
        "{dark_filled}"
    );
    assert!(dark_filled.contains("color:var(--ink)"), "{dark_filled}");
}

/// C1: product-visible copy is plain language; raw audit keys live in the copy payload.
#[test]
fn p2_machine_details_use_plain_language_and_keep_raw_facts_in_copy() {
    let html = page_with_view(&facts(), None, Some("machine"), "test-boot").into_string();
    let visible = visible_page(&html);
    // The machine pane names plain destinations and artifacts, not raw audit field names.
    for plain in [
        "<dt>MCP endpoint</dt>",
        "<dt>Install token</dt>",
        "<dt>Read it</dt>",
    ] {
        assert!(visible.contains(plain), "{plain} is a plain row label");
    }
    assert!(
        visible.contains("<dt>Console</dt>") && visible.contains("console.example.test"),
        "the linked console is named plainly, without raw audit keys"
    );
    for raw in ["pid 4242", "lastVerdict", "repairOffset"] {
        assert!(!visible.contains(raw), "{raw} must not be product-visible");
    }
    assert!(
        visible.contains("The path below is where it reads the token"),
        "the token path needs plain-language guidance"
    );
    let text = diagnostics(&facts());
    assert!(
        text.contains("pid 4242"),
        "support facts stay in the copy payload"
    );
    assert!(
        text.contains("last verdict: verified"),
        "the raw verdict stays in the copy payload"
    );
}

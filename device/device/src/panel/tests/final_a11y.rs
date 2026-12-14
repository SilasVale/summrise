use super::*;

/// The 12px floor applies to every visible label, including the small mobile metadata that
/// used to be 9.5-11.5px. Truncation, not shrinking type, keeps the sticky header stable.
#[test]
fn final_panel_text_never_drops_below_12px() {
    let css = style_sheet();
    for selector in [
        ".final-machine-card .card-version",
        ".final-machine-card .card-scope",
        ".final-copy",
        ".final-pill",
        ".final-stat .label",
        ".final-detail .crumb",
        ".settings-row > summary .row-title small",
        ".final-mobile-summary .card-version",
        ".final-mobile-summary .card-scope",
        ".local-tabbar a",
    ] {
        let text = rule(&css, selector);
        assert!(
            text.contains("font-size:12px")
                || text.contains("font-size:12.5px")
                || text.contains("font-size:13px"),
            "{selector} must stay at or above the 12px floor: {text}"
        );
    }
    assert!(
        rule(&css, ".final-stat .value").contains("overflow-wrap:anywhere"),
        "long version/channel strings wrap instead of overflowing the mobile strip"
    );
}

/// Unique ids, resolvable anchors, a named stat group and non-duplicated SVG defs.
#[test]
fn final_panel_a11y_ids_anchors_and_groups_are_resolvable() {
    let html = page(&facts(), None, "test-boot").into_string();
    let id = "machine-copy-status";
    assert_eq!(
        html.matches(&format!("id=\"{id}\"")).count(),
        1,
        "{id} must appear exactly once"
    );
    assert!(
        !html.contains("id=\"sidebar-copy-status\""),
        "no sidebar copy status remains"
    );
    assert!(
        !html.contains("id=\"copy-status\""),
        "no duplicate copy status"
    );
    assert!(
        html.contains("role=\"group\" aria-label=\"Machine at a glance\""),
        "the stat strip has an accessible grouping"
    );
    assert!(
        html.contains("href=\"/panel?view=machine#machine-details\"")
            && html.contains("href=\"/panel?view=machine#updates\""),
        "both in-page links reach a view where their target is visible"
    );
    assert_eq!(
        html.matches("stroke=\"#e8590c\"").count(),
        1,
        "one painted brand mark (N3b): exactly one orange sun arc"
    );
    assert!(
        html.contains("stroke=\"currentColor\"") && !html.contains("summrise-sky"),
        "the inline brand mark is master A: currentColor S, no gradient tile"
    );
    assert_eq!(
        html.matches("summrise-sky-mobile").count(),
        0,
        "one painted brand mark: the duplicate mobile copy is gone"
    );
    assert!(
        html.contains("aria-hidden=\"true\" focusable=\"false\""),
        "the decorative brand mark is hidden from assistive tech"
    );
}

/// The keyboard contract lives in the assets: roving tabs, Escape/focus restore on the
/// mobile sheet, a hash handler that opens collapsed details, and scoped copy feedback.
#[test]
fn final_panel_keyboard_and_copy_feedback_follow_the_active_control() {
    let js = include_str!("../../../assets/panel-workspace.js");
    for snippet in [
        "tab.tabIndex = 0",
        "event.key === \"Escape\"",
        "sheetTrigger.focus()",
        "sheetMaster.setAttribute(\"inert\", \"\")",
        "window.addEventListener(\"hashchange\", openHashTarget)",
    ] {
        assert!(
            js.contains(snippet),
            "the keyboard contract needs {snippet}"
        );
    }
    assert!(
        COPY_SCRIPT.contains("button.closest(\".local-sidebar, .machine-details\")"),
        "copy feedback resolves in the button's own view"
    );
}

/// Rendered current-page semantics belong to the nav the reader can actually see: the desktop
/// rail at wide widths and the bottom app bar on a phone. A closed disclosure is not a nav.
#[test]
fn the_rendered_current_marker_is_owned_by_the_visible_nav() {
    let js = include_str!("../../../assets/panel-workspace.js");
    assert!(
        js.contains("document.querySelector(\"nav.local-tabbar\")"),
        "the runtime must be able to mark the visible phone app bar"
    );
    assert!(
        js.contains("removeAttribute(\"aria-current\")")
            && js.contains("setAttribute(\"aria-current\", \"page\")"),
        "the runtime moves the single page token to the rendered nav, clearing closed menu links"
    );
    assert!(
        js.contains("window.matchMedia(\"(max-width: 700px)\")"),
        "the owner follows the same breakpoint as the CSS nav surfaces"
    );
}

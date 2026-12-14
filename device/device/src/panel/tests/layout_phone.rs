use super::*;

#[test]
fn the_status_strip_labels_a_dev_build_instead_of_borrowing_a_channel() {
    let mut dev = facts();
    dev.sha256.clear();
    dev.version = "0.1.0".to_owned();
    dev.channel = "stable".to_owned();
    let html = page(&dev, None, "test-boot").into_string();
    assert!(
        html.contains("v0.1.0") && html.contains("dev build · unsigned checkout"),
        "the version tile and the unsigned-channel row tell one truthful story: {html}"
    );
    assert!(
        html.contains("unverified"),
        "an unsigned checkout states it has no verified digest"
    );
    assert!(
        !html.contains("v0.1.0 · Stable") && !html.contains(">stable</dd>"),
        "a dev binary is never presented as a signed Stable release"
    );
}

#[test]
fn the_workspace_shell_anchors_the_status_strip_at_the_viewport_bottom() {
    let css = style_sheet();
    let column = rule(&css, ".local-workspace-body");
    assert!(column.contains("min-height:100vh"), "{column}");
    assert!(column.contains("flex-direction:column"), "{column}");
    let main = rule(&css, ".local-workspace main");
    assert!(
        main.contains("flex:1 0 auto"),
        "main grows so the footer falls: {main}"
    );
    let bar = rule(&css, ".statusbar");
    assert!(bar.contains("min-height:40px"), "{bar}");
    assert!(bar.contains("border-top:1px solid var(--line)"), "{bar}");
    assert!(bar.contains("env(safe-area-inset-bottom"), "{bar}");
    assert!(
        css.contains(".statusbar { min-height: calc(112px + env(safe-area-inset-bottom, 0px));"),
        "the mobile fixed action gets its own row below the status text"
    );
    assert!(
        css.contains("body.local-workspace { display:flex; flex-direction:column; height:100vh; }"),
        "on mobile the menu and the column share one viewport-height flex parent"
    );
    assert!(
        css.contains(".local-workspace-body { flex:1 1 auto; min-height:0; overflow:auto; }"),
        "the mobile column shrinks to the viewport and scrolls inside itself"
    );
    assert!(
        css.contains(".statusbar { position:sticky; bottom:0; z-index:10; }"),
        "the status strip stays pinned while the column scrolls"
    );
}

#[test]
fn the_phone_has_one_bottom_app_bar_and_a_scroll_area_that_clears_it() {
    let css = style_sheet();
    assert_eq!(
        css.split(FINAL_PHONE_APP_BAR).count(),
        2,
        "the phone fix is in the sheet exactly once"
    );
    assert_eq!(
        css.split(FINAL_PHONE_APP_BAR).nth(1),
        Some(""),
        "the phone fix is the last cascade layer"
    );
    let phone = FINAL_PHONE_APP_BAR;
    assert!(
        phone.contains("@media (max-width:700px) {"),
        "the fix is phone-only, so the 1280 layout is unchanged: {phone}"
    );
    assert!(
        rule(phone, ".statusbar").contains("display:none"),
        "the redundant strip is hidden, leaving one bottom app bar"
    );
    assert!(
        rule(phone, ".local-tabbar a .tab-icon").contains("display:none"),
        "the single-letter decoration is gone; the label is the name"
    );
    let bar = rule(phone, ".local-tabbar");
    assert!(
        bar.contains("order:2") && bar.contains("position:static"),
        "the bar is a flex child at the viewport bottom, never an overlay: {bar}"
    );
    assert!(
        bar.contains("env(safe-area-inset-bottom,0px)"),
        "the bar carries its own safe area: {bar}"
    );
    assert!(
        rule(phone, ".local-workspace-body").contains("order:1"),
        "the scrolling column precedes the bar in the flex flow"
    );
    assert!(
        rule(phone, ".local-workspace main")
            .contains("padding-bottom:calc(72px + env(safe-area-inset-bottom,0px))"),
        "the last card clears the in-flow bar with a full bar-height of room"
    );
    assert!(
        rule(phone, ".local-workspace-body")
            .contains("scroll-padding-bottom:calc(80px + env(safe-area-inset-bottom,0px))"),
        "an in-column jump lands above the bar, not under it"
    );
    assert!(
        rule(phone, ".final-mobile-summary").contains("padding:4px 16px"),
        "the summary is compact so the CTA clears the bar at 778px too"
    );
    assert!(
        rule(phone, ".local-mobile-menu > summary::after").contains("margin-right:8px"),
        "the menu chevron stays inside its gutter"
    );
    // The duplicate footer status line is gone: one strip in Overview owns the status, and
    // Machine details opens from the top bar on every breakpoint.
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        html.contains(r#"class="ops-status" aria-label="Machine status""#)
            && !html.contains(r#"<footer class="statusbar">"#)
            && html.contains("Machine details"),
        "one status strip, no duplicate footer line"
    );
}

/// The filled CTA keeps desktop density, but the same control must clear the 40px touch floor
/// once it is reachable by finger. The phone layer comes last AND repeats the scoped selector,
/// otherwise `.local-workspace .final-btn` (higher specificity than `.final-btn`) keeps winning.
#[test]
fn final_buttons_keep_desktop_density_and_clear_the_phone_touch_floor() {
    let desktop = rule(FINAL_S5, ".final-btn, .local-workspace .final-btn");
    assert!(
        desktop.contains("min-height:32px"),
        "desktop keeps the compact 32px CTA: {desktop}"
    );
    assert!(
        desktop.contains("background:var(--ink)") && desktop.contains("color:var(--panel)"),
        "the phone override must not repaint the S5 ink primary button: {desktop}"
    );
    assert!(
        FINAL_PHONE_APP_BAR.contains("@media (max-width:700px)"),
        "the touch floor is phone-only"
    );
    let phone = rule(
            FINAL_PHONE_APP_BAR,
            ".final-btn, .local-workspace .final-btn, .ops-mode, .local-mobile-menu nav a, .workspace-session-form button",
        );
    assert!(
        phone.contains("min-height:44px"),
        "the scoped selector must beat the 32px base rule: {phone}"
    );
}

/// A closed mobile menu must not leave its two route links laid out under the sticky page
/// header. Chromium keeps a closed `<details>` child's box, so those 358x32 links read as
/// visible-but-occluded to hit testing; hiding the nav until `open` removes the phantom
/// targets without touching the desktop menu or the menu's markup.
#[test]
fn the_closed_mobile_menu_hides_its_route_links_from_hit_testing() {
    let selector = ".local-mobile-menu:not([open]) > nav";
    assert_eq!(
        style_sheet().matches(selector).count(),
        1,
        "the closed-menu rule is in the sheet exactly once"
    );
    assert!(
        rule(FINAL_PHONE_APP_BAR, selector).contains("display:none"),
        "the closed menu's nav is not a phantom hit target under the sticky header"
    );
    assert!(
        FINAL_PHONE_APP_BAR.contains("@media (max-width:700px)"),
        "the fix is phone-only, so 1280 keeps its desktop layout"
    );
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        html.contains(r#"<details class="local-mobile-menu""#),
        "the disclosure markup stays; opening it still shows both links"
    );
}

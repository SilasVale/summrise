use super::*;

/// The shipped layout is the evidence's Desktop B + Mobile M2 recommendation, not the mock's
/// split rail. It keeps one vertical flow, a compact mobile hero, one scrollable tab row and a
/// thumb-reachable primary action that never covers the last card or clips an explanation.
#[test]
fn the_recommended_layout_is_desktop_b_and_mobile_m2() {
    for rule in [
        "@media (min-width:901px)",
        "max-width:1440px",
        "grid-template-columns:minmax(0,1fr)",
        "grid-column:2; grid-row:1",
        "grid-column:1; grid-row:3",
        "grid-column:2; grid-row:3",
        "grid-column:2; grid-row:4",
        "grid-column:1 / -1; grid-row:5",
        "height:180px !important",
        "@media (max-width:640px)",
        "font-size:20px",
        "order:1; display:flex; flex-direction:column",
        "order:2;",
        "flex-wrap:nowrap; gap:2px",
        "overflow-x:auto",
        "height:112px !important",
        "position:fixed;left:0;right:0;bottom:0",
        "padding:12px 16px 84px",
        "env(safe-area-inset-bottom)",
        "scroll-padding-bottom:84px",
        "scroll-margin-bottom:84px",
    ] {
        assert!(
            MACOS_V2_LAYOUT.contains(rule),
            "{rule} is the recommended layout: {MACOS_V2_LAYOUT}"
        );
    }
    assert!(
        !MACOS_V2_LAYOUT.contains("grid-row:6"),
        "the desktop activity rows end at 5; no empty row 3 band"
    );
    assert!(
        !MACOS_V2_LAYOUT.contains("text-overflow:ellipsis"),
        "no explanation is clipped away; the hint wraps"
    );
    assert!(
        !MACOS_V2_LAYOUT.contains("workspace-session-summary { display:none"),
        "a session summary is restyled, never hidden"
    );
    assert!(
        MACOS_V2_LAYOUT.contains(
            ".workspace-activity > p.hint, .workspace-activity > .workspace-session-summary p"
        ),
        "both repaired machine-work and real session summaries are laid out"
    );
    let html = page(&facts(), Some("machine"), "test-boot").into_string();
    for hook in [
        "id=\"session-end\"",
        "class=\"workspace-counts\"",
        "id=\"enroll-form\"",
    ] {
        assert!(html.contains(hook), "{hook} survives the layout change");
    }
}

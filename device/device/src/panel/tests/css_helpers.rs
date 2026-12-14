use super::*;

/// One rule by its exact opening selector, out of the panel's own sheet.
pub(crate) fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
    let needle = format!("{selector} {{");
    let at = css
        .find(&needle)
        .unwrap_or_else(|| panic!("the sheet styles {selector}: {css}"));
    let open = at + needle.len() - 1;
    let close = css[open..].find('}').expect("the rule closes") + open;
    &css[at..=close]
}

/// Product-visible markup minus the hidden Copy diagnostics payload. The payload intentionally
/// keeps raw support facts, so a product-copy leak check must look at what a reader sees.
pub(crate) fn visible_page(html: &str) -> String {
    let marker = r#"<pre id="diagnostics" hidden>"#;
    let (before, after) = html
        .split_once(marker)
        .unwrap_or_else(|| panic!("the diagnostics payload is in the page"));
    let (_, tail) = after.split_once("</pre>").expect("the payload closes");
    format!("{before}{tail}")
}

/// The forced-colors fallback block, by its media query.
fn forced_colors(css: &str) -> &str {
    let at = css
        .find("@media (forced-colors: active)")
        .expect("the sheet has a forced-colors fallback");
    let open = css[at..].find('{').expect("the media opens") + at;
    let close = css[open..].rfind('}').expect("the media closes") + open;
    &css[at..=close]
}

/// **THE PANEL'S FOCUS RING IS THE SAME VISIBLE ACCENT OUTLINE, NOT A 1.37:1 HALO.** The shipped
/// 2 px `--accent` outline measures 4.84:1 on the paper; a forced-colors session, which drops
/// shadows and sometimes the author's colours, keeps a `CanvasText` ring.
#[test]
fn the_panel_focus_ring_is_the_same_outline() {
    let focus = rule(COMPONENTS, ":focus-visible");
    assert!(
        focus.contains("outline: 2px solid var(--accent)") && focus.contains("outline-offset: 2px"),
        "the panel focuses with the accent outline: {focus}"
    );
    assert!(
        !focus.contains("outline: none"),
        "the panel does not hide the outline behind a halo: {focus}"
    );
    let forced = forced_colors(COMPONENTS);
    assert!(
        forced.contains("outline: 2px solid CanvasText"),
        "a forced-colors session keeps a visible ring: {forced}"
    );
}

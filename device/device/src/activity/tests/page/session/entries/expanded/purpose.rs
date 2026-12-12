//! The ledger's purpose in the document face, and the focus ring on every control.

use super::*;

/// **THE DOCUMENT FACE IS A ROLE, NOT A NEW SIZE (the light contract).** The transaction's purpose,
/// the receipt's headline and the page's brand word are the document; the test reads the named
/// rules in the rendered sheet, because a computed face is not a question a string can answer.
#[test]
fn the_ledger_purpose_is_set_in_the_document_face() {
    let at = BOOT + 1_000;
    let html = page(&ledger(
        vec![
            tagged_begin(1, at, "files.read", None, "txn-1"),
            tagged_end(1, at + 100, true, "txn-1"),
        ],
        vec![txn("txn-1", "fix the parser", None, "committed", at)],
        vec![],
        None,
    ))
    .into_string();
    assert!(
        html.contains(r#"<h2 class="ledger-purpose">fix the parser</h2>"#),
        "the purpose the claim declared is the line under its time: {html}"
    );
    let css = css_of(&html);
    for selector in [
        ".ledger-purpose",
        ".receipt-big",
        ".activity-brand .brand-name",
    ] {
        let declarations = rule(css, selector);
        assert!(
            declarations.contains("font-family:var(--font)"),
            "{selector} is the document face: {declarations}"
        );
    }
}

/// **EVERY CONTROL CARRIES THE VISIBLE ACCENT OUTLINE, ON BOTH RUST PAGES.** A link, a button, the
/// filter select and each disclosure summary of the ledger must show where the keyboard is. The
/// shipped 2 px outline (`--accent`, 4.84:1 on the paper) is the ring; the refraction halo alone
/// composites to 1.37:1 and is not a focus indicator. The panel's universal `:focus-visible`
/// declares the same block, and both keep a `CanvasText` fallback for forced-colors sessions,
/// which drop shadows and sometimes the author's colours.
#[test]
fn the_ledger_has_a_focus_ring_on_every_control() {
    let at = BOOT + 1_000;
    let html = page(&ledger(
        vec![
            tagged_begin(1, at, "files.read", None, "txn-1"),
            tagged_end(1, at + 100, true, "txn-1"),
        ],
        vec![txn("txn-1", "fix the parser", None, "committed", at)],
        vec![],
        None,
    ))
    .into_string();
    let css = css_of(&html);
    let focus = rule(css, "a:focus-visible");
    for selector in [
        "a:focus-visible",
        "button:focus-visible",
        "select:focus-visible",
        "summary:focus-visible",
    ] {
        assert!(
            focus.contains(selector),
            "{selector} is one of the controls the ring covers: {focus}"
        );
    }
    assert!(
        focus.contains("outline: 2px solid var(--accent)") && focus.contains("outline-offset: 2px"),
        "the focus ring is the shipped accent outline: {focus}"
    );
    assert!(
        !focus.contains("outline: none"),
        "the outline is not removed in favour of a 1.37:1 halo: {focus}"
    );
    let forced = forced_colors(css);
    assert!(
        forced.contains("outline: 2px solid CanvasText"),
        "a forced-colors session keeps a visible ring: {forced}"
    );
    for control in ["<a ", "<select", "<summary"] {
        assert!(
            html.contains(control),
            "the page draws the {control} control the ring must cover"
        );
    }
    // One system: the panel's own sheet declares exactly the same ring and fallback.
    let panel = rule(crate::panel::COMPONENTS, ":focus-visible");
    let declarations = |block: &str| {
        let open = block.find('{').expect("the rule opens");
        let close = block.rfind('}').expect("the rule closes");
        block[open + 1..close]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(
        declarations(focus),
        declarations(panel),
        "the ledger and the panel draw one focus system: {focus} / {panel}"
    );
    assert!(
        forced_colors(crate::panel::COMPONENTS).contains("outline: 2px solid CanvasText"),
        "the panel keeps the same fallback"
    );
}

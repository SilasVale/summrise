use super::*;

/// **THE PANEL IS ON THE SAME TYPE SCALE, BY NAME.** Eighteen declarations resolved to seven
/// sizes no reader could rank, because the panel used `rem` while the console used `px` and no
/// gate read either. The first fix pinned the pixels; this one pins the shared steps themselves
/// (`--fs-2xs` … `--fs-xl`), so the two surfaces cannot drift apart again — a raw pixel value is
/// now the failure, not a value outside a list.
#[test]
fn the_panel_uses_the_shared_type_scale() {
    const ALLOWED: [&str; 9] = [
        "--fs-2xs",
        "--fs-xs",
        "--fs-sm",
        "--fs-base",
        "--fs-md",
        "--fs-lg",
        "--fs-xl",
        "--fs-goal",
        "--fs-purpose",
    ];
    let mut rest = COMPONENTS;
    let mut seen = std::collections::BTreeSet::new();
    while let Some(at) = rest.find("font-size:") {
        let after = &rest[at + "font-size:".len()..];
        let end = after.find([';', '}']).unwrap_or(after.len());
        let value = after[..end].trim();
        if !value.starts_with("inherit") {
            seen.insert(value.to_owned());
            assert!(
                ALLOWED.iter().any(|token| value.contains(token)),
                "font-size:{value} is not one of the shared steps {ALLOWED:?}"
            );
        }
        rest = &after[end..];
    }
    assert!(!seen.is_empty(), "the panel declares no font sizes at all");
}

/// **SPACING IS THE RHYTHM, AND THE RHYTHM IS THE TOKENS.** Sixty-one padding, margin and gap
/// declarations used ten pixel values; nine of them were exactly the shared steps and the tenth
/// (32) was a step the scale was missing. They are tokens now, and a bare length in one of those
/// properties is the failure.
#[test]
fn the_panel_uses_the_shared_spacing_steps() {
    const PROPERTIES: [&str; 5] = ["padding", "margin", "gap", "row-gap", "column-gap"];
    let mut rest = COMPONENTS;
    let mut seen = 0;
    while let Some(at) = PROPERTIES
        .iter()
        .filter_map(|name| rest.find(&format!("{name}:")))
        .min()
    {
        let after = &rest[at..];
        let end = after.find([';', '}']).unwrap_or(after.len());
        let declaration = &after[..end];
        seen += 1;
        assert!(
            !declaration.contains("px"),
            "spacing is written in pixels: {declaration}"
        );
        rest = &after[end..];
    }
    assert!(seen > 0, "the panel declares no spacing at all");
}

/// **A TRACKING VALUE IS A STEP, NOT A NUMBER.** The panel set 0.08, 0.05 and -0.02 by hand while
/// the console set 0.05, 0.04 and -0.011: six numbers for three intents, and nothing read either
/// sheet. The steps are tokens now (`--tracking-eyebrow`, `--tracking-label`, `--tracking-tight`),
/// and a bare length here is the failure.
#[test]
fn the_panel_uses_the_shared_tracking_steps() {
    let mut rest = COMPONENTS;
    let mut seen = 0;
    while let Some(at) = rest.find("letter-spacing:") {
        let after = &rest[at + "letter-spacing:".len()..];
        let end = after.find([';', '}']).unwrap_or(after.len());
        let value = after[..end].trim();
        seen += 1;
        assert!(
            value.starts_with("var(--tracking-") || value == "normal" || value == "inherit",
            "letter-spacing:{value} is not a shared step"
        );
        rest = &after[end..];
    }
    assert!(seen > 0, "the panel declares no letter spacing at all");
}

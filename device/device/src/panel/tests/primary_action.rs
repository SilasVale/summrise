use super::*;

/// The panel's primary action and its console chip were the two places the surface claimed
/// something the tokens or the process could not back up.
#[test]
fn the_primary_action_and_the_console_chip_tell_the_truth() {
    let css = COMPONENTS;
    assert!(
        css.contains("background: var(--accent-solid); color: var(--accent-fg)"),
        "the submit button must be the measured pair: --accent is a foreground, not a fill"
    );
    assert!(
        !css.contains("background: var(--accent); color: #fff"),
        "a fill drawn in the accent's foreground value is not the measured pair"
    );
    assert!(
        css.contains("#term-pty, #term-serial, #term-close"),
        "the terminal's five controls must not fall back to UA defaults"
    );
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        html.contains("retried after 2 failed attempts"),
        "a recorded failure is named: {html}"
    );

    let mut first = facts();
    first.console_attempt = None;
    first.console_url = None;
    let html = page(&first, None, "test-boot").into_string();
    assert!(
        !html.contains("no failed attempt since this process started"),
        "an unlinked card does not print a row about a link that does not exist: {html}"
    );
    assert!(
        html.contains("In the console, create a one-time enrollment code"),
        "the card carries the instruction instead: {html}"
    );
    assert!(
        html.contains(r#"<span id="console-chip" class="chip muted">"#),
        "and the chip beside the title carries the state: {html}"
    );
    assert!(
        !html.contains("class=\"chip ok\" id=\"console-chip\""),
        "the chip must not be green when nothing was observed: {html}"
    );
}

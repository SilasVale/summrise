use super::*;

/// The Updates card's two moments are the LAST ones, not a current target: `to` is the target of
/// the last applied update, which can be older than the build above it. The labels say so, the
/// last check the state actually carries is drawn, and both moments are local with the exact UTC
/// instant in the title (the workspace clock is local too).
#[test]
fn the_updates_card_labels_the_last_result_and_shows_the_last_check_locally() {
    let check_at = Local
        .with_ymd_and_hms(2026, 11, 6, 17, 26, 2)
        .single()
        .expect("a real local time")
        .timestamp_millis() as u64;
    let result_at = Local
        .with_ymd_and_hms(2026, 11, 4, 19, 11, 5)
        .single()
        .expect("a real local time")
        .timestamp_millis() as u64;
    let mut facts = facts();
    facts.state = Some(json!({
        "schema": 1,
        "update": {
            "phase": "idle",
            "to": "0.3.273",
            "outcome": "applied",
            "lastResultAtMs": result_at,
            "lastCheck": { "atMs": check_at, "trigger": "channel" }
        }
    }));

    let html = page(&facts, None, "test-boot").into_string();
    let card = html
        .split(r#"<dl id="updates">"#)
        .nth(1)
        .and_then(|rest| rest.split("</dl>").next())
        .expect("the Updates card is on the page");

    assert!(card.contains("<dt>Last target</dt>"), "{card}");
    assert!(card.contains("<dt>Last outcome</dt>"), "{card}");
    assert!(card.contains("<dt>Last check</dt>"), "{card}");
    assert!(
        !card.contains("<dt>Target</dt>"),
        "the applied target is never a current target: {card}"
    );
    assert!(card.contains("<dd>0.3.273</dd>"), "{card}");
    assert!(card.contains("<dd>applied</dd>"), "{card}");
    assert!(card.contains("2026-11-04 19:11:05"), "{card}");
    assert!(card.contains("2026-11-06 17:26:02"), "{card}");
    assert!(
        card.contains(&format!(
            r#"title="{}""#,
            crate::store::format_utc(check_at / 1_000)
        )),
        "the exact instant is in the last check's title: {card}"
    );
    assert!(
        card.contains(&format!(
            r#"title="{}""#,
            crate::store::format_utc(result_at / 1_000)
        )),
        "the exact instant is in the last result's title: {card}"
    );
}

/// A state document written before `lastCheck` existed has no check to show; the card says it
/// was not recorded rather than inventing "never" or a time.
#[test]
fn the_updates_card_says_the_last_check_was_not_recorded() {
    let html = page(&facts(), None, "test-boot").into_string();
    let card = html
        .split(r#"<dl id="updates">"#)
        .nth(1)
        .and_then(|rest| rest.split("</dl>").next())
        .expect("the Updates card is on the page");

    assert!(card.contains("<dt>Last check</dt>"), "{card}");
    assert!(card.contains("not recorded"), "{card}");
}

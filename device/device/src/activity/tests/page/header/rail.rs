//! The side rail: sessions, holders, the legend and token ids.

use super::*;

#[test]
fn the_side_rail_names_sessions_holders_and_the_legend() {
    let mut session = session_facts("session-1", "the operator", true);
    session.open_txn = Some("txn-1".to_owned());
    let html = page(&ledger(Vec::new(), Vec::new(), vec![session], None)).into_string();

    assert!(
        html.contains(r#"class="ledger-rail local-support""#),
        "the rail: {html}"
    );
    assert!(
        html.contains("session-1") && html.contains("the operator"),
        "the rail names the session and its holder: {html}"
    );
    assert!(
        html.contains(r#"class="session-dot live""#),
        "a live session carries the live dot: {html}"
    );
    assert!(
        html.contains("claim — what the AI says it is doing")
            && html.contains("fact — what the machine observed"),
        "the rail's legend tells claims from facts: {html}"
    );
    assert!(
        html.contains(r#"data-record-rows=""#) && html.contains("bounded tail"),
        "the rail states the record's bound: {html}"
    );
    assert!(
        html.contains(
            r#"<p class="rail-record" data-record-rows="0">0 rows in this bounded tail</p>"#
        ),
        "the rail prints its count once, not twice: {html}"
    );
}

#[test]
fn a_long_token_id_is_attributed_by_its_first_eight_characters() {
    const TOKEN: &str = "21b2931637748caebf7128f87bcd500bc509e239938df85c2ec64fe57b7cc209";
    let holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Token,
        token_id: Some(TOKEN.to_owned()),
    };
    let label = panel::holder_label(&holder);
    let session = session_with_goal("session-1", &label, "Round 27 live proof", &label);
    let mut txn = txn(
        "txn-1",
        "Round 27 live proof",
        Some("session-1"),
        "committed",
        BOOT + 10_000,
    );
    txn.author = label;
    let html = page(&ledger(Vec::new(), vec![txn], vec![session], None)).into_string();

    let rail = html
        .find(r#"<span class="rail-holder">"#)
        .expect("the rail names the holder");
    assert!(
        html[rail..].starts_with(r#"<span class="rail-holder">token 21b29316</span>"#),
        "the rail prints the token's first eight characters, not its hash: {}",
        &html[rail..]
    );
    assert!(
        !html.contains(TOKEN),
        "the 64-character token id is nowhere on the page: {html}"
    );
}

#[test]
fn a_short_token_id_is_unchanged_in_the_rail() {
    let holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Token,
        token_id: Some("srm_7f".to_owned()),
    };
    let label = panel::holder_label(&holder);
    let html = page(&ledger(
        Vec::new(),
        Vec::new(),
        vec![session_facts("session-1", &label, true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(r#"<span class="rail-holder">token srm_7f</span>"#),
        "a short id is shown whole, not shortened: {html}"
    );
}

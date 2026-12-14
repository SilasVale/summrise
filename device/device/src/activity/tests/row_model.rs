//! The audit-to-row model: pairing, turns, actors, the wire shape and the closed vocabularies.

use super::*;

#[test]
fn activity_adapter_preserves_the_browser_denial_fixture() {
    let fixture: ActivityProfileFixture = serde_json::from_str(include_str!(
        "../../../../activity-contract/v1/fixtures/activity-browser-refused.json"
    ))
    .unwrap();
    let time = ActivityFixtureTimeFormatter::from_labels(&fixture.time_labels);

    let workspace =
        WorkspaceProfileAdapter::adapt(&fixture.canonical, &time).expect("workspace adapter");
    assert_eq!(workspace.group, ResourceGroup::Browser);
    assert_eq!(workspace.status, CallStatus::Refused);

    let activity = activity_row(&fixture.canonical, &time).expect("Activity adapter");
    assert_eq!(activity.group, "other");
    assert_eq!(activity.status, "failed");
    assert_eq!(activity.decision, "deny");
    assert_eq!(
        serde_json::to_value(activity).unwrap(),
        fixture.expected_activity,
        "the Activity wire retains every legacy field"
    );
}

#[test]
fn activity_session_attribution_uses_the_contract_legacy_terminal_rule() {
    let at = 1_700_000_000_000;
    let terminal = begin(
        1,
        at,
        "terminal.write",
        Some("session=session-a command=echo fixture"),
    );
    let browser = begin(
        2,
        at,
        "browser.open",
        Some("session=session-a url=https://example.test"),
    );
    let terminal_record =
        canonical_call_record(&terminal, None, 10, None, NOW, BOOT).expect("terminal record");
    let browser_record =
        canonical_call_record(&browser, None, 20, None, NOW, BOOT).expect("browser record");

    assert_eq!(
        terminal_record.event.session.as_deref(),
        Some("session-a command=echo fixture")
    );
    assert_eq!(browser_record.event.session, None);
    assert_eq!(
        crate::activity_contract::activity_session(
            "terminal.write",
            "session=session-a command=echo fixture",
        ),
        "session-a command=echo fixture"
    );
    assert_eq!(
        crate::activity_contract::activity_session(
            "browser.open",
            "session=session-a url=https://example.test",
        ),
        ""
    );
}

#[test]
fn canonical_records_use_the_real_boot_identity_without_changing_activity_wire() {
    let at = 1_700_000_000_000;
    let begin = begin(7, at, "terminal.write", None);
    let end = end(7, at, true, None);
    let first = canonical_call_record(&begin, None, 10, None, NOW, BOOT)
        .expect("first boot's canonical call");
    let second = canonical_call_record(&begin, None, 10, None, NOW, BOOT + 1)
        .expect("second boot's canonical call");
    let first_orphan =
        canonical_orphan_record(&end, 20, Some(20), BOOT).expect("first boot's canonical orphan");
    let second_orphan = canonical_orphan_record(&end, 20, Some(20), BOOT + 1)
        .expect("second boot's canonical orphan");

    assert_eq!(first.event.source_boot, BOOT.to_string());
    assert_eq!(first.event.key, format!("{BOOT}:7"));
    assert_eq!(second.event.source_boot, (BOOT + 1).to_string());
    assert_eq!(second.event.key, format!("{}:7", BOOT + 1));
    assert_ne!(first.event.key, second.event.key);
    assert_ne!(first_orphan.event.key, second_orphan.event.key);
    assert_eq!(first.event.call_id, Some(7));
    assert_eq!(second.event.call_id, Some(7));

    let time = ActivityFixtureTimeFormatter(BTreeMap::from([(
        at,
        ActivityTimeLabel {
            time: "10:00:00".to_owned(),
            date_time: "2023-11-14T22:13:20Z".to_owned(),
        },
    )]));
    let first_wire = serde_json::to_value(activity_row(&first, &time).unwrap()).unwrap();
    let second_wire = serde_json::to_value(activity_row(&second, &time).unwrap()).unwrap();
    assert_eq!(
        first_wire, second_wire,
        "canonical boot identity stays out of Activity wire"
    );
}

#[test]
fn canonical_call_records_use_contract_group_and_status_classification() {
    let at = 1_700_000_000_000;
    let cases = [
        (
            "browser.open",
            "deny",
            None,
            ResourceGroup::Browser,
            CallStatus::Refused,
        ),
        (
            "terminal.write",
            "allow",
            None,
            ResourceGroup::Terminal,
            CallStatus::Running,
        ),
        (
            "files.read",
            "allow",
            Some(true),
            ResourceGroup::Files,
            CallStatus::Ok,
        ),
        (
            "runs.exec",
            "ask",
            Some(true),
            ResourceGroup::Runs,
            CallStatus::Refused,
        ),
        (
            "mystery.tool",
            "allow",
            Some(false),
            ResourceGroup::Other,
            CallStatus::Failed,
        ),
    ];

    for (tool, decision, ok, group, status) in cases {
        let mut begin = begin(1, at, tool, None);
        begin["decision"] = json!(decision);
        let end = ok.map(|ok| {
            json!({
                "id": 1,
                "ts_ms": at + 1_000,
                "event": "end",
                "ok": ok,
                "transport": "loopback",
            })
        });
        let end_seq = end.as_ref().map(|_| 20);
        let record = canonical_call_record(&begin, end.as_ref(), 10, end_seq, NOW, BOOT)
            .expect("canonical record");

        assert_eq!(record.event.group, group, "{tool}");
        assert_eq!(record.event.status, status, "{tool}");
        assert_eq!(
            record.event.group,
            crate::activity_contract::ResourceGroup::from_tool(tool),
            "{tool}"
        );
        assert_eq!(
            record.event.status,
            crate::activity_contract::call_status(
                Some(decision),
                end.is_some(),
                end.as_ref()
                    .and_then(|line| line.get("ok").and_then(Value::as_bool)),
            ),
            "{tool}"
        );
    }
}

#[test]
fn transcript_rows_keep_profile_fields_turns_and_orphan_ends() {
    let at = 1_700_000_000_000;
    let audit = vec![
        json!({
            "id": 7,
            "ts_ms": at,
            "event": "begin",
            "tool": "browser.open",
            "decision": "deny",
            "transport": "panel",
            "args": "url=https://example.invalid/",
        }),
        json!({
            "id": 7,
            "ts_ms": at + 2_000,
            "event": "end",
            "ok": false,
            "outcome": "denied by fixture policy",
            "error_kind": "denied",
            "transport": "panel",
        }),
        begin(8, at + 10_000, "runs.exec", Some("echo bounded")),
        json!({
            "id": 8,
            "ts_ms": at + 11_500,
            "event": "end",
            "ok": true,
            "outcome": "started",
            "transport": "panel",
            "run_id": "run-8",
        }),
        begin(9, at + 20_000, "terminal.write", Some("session=session-9")),
        end(9, at + 20_500, true, None),
        json!({
            "id": 10,
            "ts_ms": at + 30_000,
            "event": "end",
            "ok": false,
            "outcome": "late failure",
            "error_kind": "tool_failed",
            "transport": "panel",
            "run_id": "run-late",
        }),
    ];
    let calls = rows(&audit, at + 40_000, BOOT);

    assert_eq!(calls.len(), 4, "three calls and one orphan end");
    let browser = &calls[0];
    assert_eq!(browser.group, "other");
    assert_eq!(browser.status, "failed");
    assert!(browser.failed);
    assert_eq!(browser.decision, "deny");
    assert_eq!(browser.caller, "panel");
    assert_eq!(browser.args, "url=https://example.invalid/");
    assert_eq!(browser.outcome, "denied by fixture policy");
    assert_eq!(browser.error, "denied");
    assert_eq!(browser.run_id, "");
    assert_eq!(browser.duration_ms, 2_000);
    assert_eq!(browser.started, "2023-11-14T22:13:20Z");
    assert_eq!(browser.verb, "open a browser");
    assert!(browser.turn);
    assert_eq!(browser.turn_label, browser.time);

    let run = &calls[1];
    assert_eq!(run.group, "runs");
    assert_eq!(run.status, "ok");
    assert_eq!(run.caller, "loopback");
    assert_eq!(run.args, "echo bounded");
    assert_eq!(run.outcome, "started");
    assert_eq!(run.run_id, "run-8");
    assert_eq!(run.duration_ms, 1_500);
    assert_eq!(run.started, "2023-11-14T22:13:30Z");
    assert_eq!(run.verb, "run a command");
    assert!(run.turn);
    assert_eq!(run.turn_label, run.time);

    let terminal = &calls[2];
    assert_eq!(terminal.group, "terminal");
    assert_eq!(terminal.session, "session-9");
    assert_eq!(terminal.verb, "type into a terminal");
    assert_eq!(terminal.started, "2023-11-14T22:13:40Z");
    assert!(terminal.turn);
    assert_eq!(terminal.turn_label, terminal.time);

    let orphan = &calls[3];
    assert_eq!(orphan.tool, "unknown");
    assert_eq!(orphan.group, "other");
    assert_eq!(orphan.status, "failed");
    assert_eq!(orphan.caller, "panel");
    assert_eq!(orphan.outcome, "late failure");
    assert_eq!(orphan.error, "tool_failed");
    assert_eq!(orphan.run_id, "run-late");
    assert_eq!(orphan.duration_ms, 0);
    assert_eq!(orphan.started, "2023-11-14T22:13:50Z");
    assert!(orphan.turn);
    assert_eq!(orphan.turn_label, orphan.time);
}

#[test]
fn a_begin_without_an_end_is_a_running_row() {
    let at = BOOT + 1_000;
    let audit = vec![begin(1, at, "runs.exec", Some("sleep 5"))];
    let calls = rows(&audit, at + 2_500, BOOT);
    assert!(
        calls[0].end_seq.is_none(),
        "a running row has no end sequence"
    );
    let html = page(&transcript(audit, at + 2_500)).into_string();

    let running = row(&html, 1);
    assert!(
        running.contains(r#"data-status="running""#),
        "a begin with no end is running: {running}"
    );
    assert!(
        running.contains(r#"data-end-seq="null""#),
        "the page metadata says the row has no end yet: {running}"
    );
    assert!(
        running.contains(r#"class="chip status-running">running"#),
        "the row says running, never an outcome: {running}"
    );
    assert!(
        !running.contains("status-failed"),
        "a missing end is not a failure: {running}"
    );
    assert!(
        running.contains("2.5s"),
        "the duration measures to the read instant: {running}"
    );
}

/// The four crosswalk fields are read from the audit halves and serialized additively. A legacy
/// line that wrote none of them still produces the exact old wire row.
#[test]
fn row_model_serializes_run_call_txn_and_actor_additively() {
    let at = BOOT + 1_000;
    let mut first = begin(7, at, "runs.exec", Some("command=echo hi"));
    first["run"] = json!("dev:session:boot:1");
    first["call"] = json!("call-7");
    first["txn"] = json!("txn-7");
    first["token_id"] = json!("tok_abc123");
    first["transport"] = json!("console");
    let first_rows = rows(&[first], at + 500, BOOT);
    let row = first_rows
        .iter()
        .find(|row| row.id == 7)
        .expect("the row exists");

    assert_eq!(row.run.as_deref(), Some("dev:session:boot:1"));
    assert_eq!(row.call.as_deref(), Some("call-7"));
    assert_eq!(row.txn.as_deref(), Some("txn-7"));
    let actor = row.actor.as_ref().expect("a token proved the caller");
    assert_eq!(actor.token_id.as_deref(), Some("tok_abc123"));
    assert_eq!(serde_json::to_value(actor.kind).unwrap(), json!("console"));

    let wire = serde_json::to_value(row).unwrap();
    assert_eq!(wire["run"], json!("dev:session:boot:1"));
    assert_eq!(wire["call"], json!("call-7"));
    assert_eq!(wire["txn"], json!("txn-7"));
    assert_eq!(wire["actor"]["token_id"], json!("tok_abc123"));
    assert_eq!(wire["actor"]["kind"], json!("console"));

    // An audit line with no crosswalk fields keeps the old ten-field-plus-turn wire shape.
    let legacy_rows = rows(&[begin(8, at, "files.read", None)], at + 500, BOOT);
    let legacy_wire = serde_json::to_value(&legacy_rows[0]).unwrap();
    for field in ["run", "call", "txn", "actor"] {
        assert!(
            legacy_wire.get(field).is_none(),
            "{field} is omitted when absent"
        );
    }
}

/// A line with no txn and no token still serializes to the exact pre-change field set. This is
/// the narrow, honest byte-identity claim; real authorized/transacted traffic is covered below.
#[test]
fn legacy_rows_without_txn_or_token_keep_the_exact_wire_shape() {
    const LEGACY_FIELDS: [&str; 22] = [
        "id",
        "seq",
        "end_seq",
        "at_ms",
        "time",
        "started",
        "duration_ms",
        "running",
        "tool",
        "verb",
        "group",
        "decision",
        "status",
        "failed",
        "caller",
        "args",
        "outcome",
        "error",
        "run_id",
        "session",
        "turn",
        "turn_label",
    ];
    let at = BOOT + 1_000;
    let row = rows(
        &[begin(31, at, "runs.exec", Some("command=echo hi"))],
        at + 500,
        BOOT,
    )
    .into_iter()
    .next()
    .expect("a row exists");
    let wire = serde_json::to_value(&row).unwrap();
    let keys: std::collections::BTreeSet<&str> = wire
        .as_object()
        .expect("a row is an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        LEGACY_FIELDS
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        "no crosswalk field is emitted for a bare legacy line"
    );
}

/// `AuditBegin` has always written `txn` and `token_id`, so real transacted/authorized rows
/// *do* gain two optional keys. They are additive only: stripping them restores the exact
/// legacy row, and no secret is echoed (only the token's id).
#[test]
fn transacted_authorized_rows_gain_only_optional_fields() {
    let at = BOOT + 1_000;
    let mut with_identity = begin(32, at, "runs.exec", Some("command=echo hi"));
    with_identity["txn"] = json!("txn-32");
    with_identity["token_id"] = json!("tok_32");
    let row = rows(&[with_identity], at + 500, BOOT)
        .into_iter()
        .next()
        .expect("a row exists");
    let wire = serde_json::to_value(&row).unwrap();
    assert_eq!(wire["txn"], json!("txn-32"));
    assert_eq!(wire["actor"]["token_id"], json!("tok_32"));
    assert_eq!(wire["actor"]["kind"], json!("console"));
    assert!(wire.get("run").is_none() && wire.get("call").is_none());

    let legacy = rows(
        &[begin(32, at, "runs.exec", Some("command=echo hi"))],
        at + 500,
        BOOT,
    )
    .into_iter()
    .next()
    .expect("the same call without identity fields");
    let mut stripped = wire.clone();
    let object = stripped.as_object_mut().expect("a row is an object");
    object.remove("txn");
    object.remove("actor");
    assert_eq!(
        stripped,
        serde_json::to_value(&legacy).unwrap(),
        "the new keys are the only difference from the legacy row"
    );
}

/// The device crate is binary-only: no other crate can import these items. This snapshot pins
/// the §4.1 wire contract the console lanes must re-derive for themselves, plus the closed
/// vocabularies that give the 18 kinds / 10 cards / 3 lifecycles invariant its halves.
#[test]
fn ops_row_contract_snapshot_matches_master_section_4_1() {
    const CANONICAL_KINDS: [&str; 18] = [
        "ToolBegin",
        "ToolEnd",
        "StdoutChunk",
        "StderrChunk",
        "FileOp",
        "BrowserAction",
        "BrowserFrame",
        "Screenshot",
        "Approval",
        "Decision",
        "Error",
        "Metric",
        "TxnBegin",
        "TxnEnd",
        "GoalSet",
        "SessionOpened",
        "SessionClosed",
        "Heartbeat",
    ];
    assert_eq!(CANONICAL_KINDS.len(), 18);
    assert_eq!(UI_CARDS.len(), 10);
    assert_eq!(LIFECYCLES, ["recorded", "reported", "relayed"]);

    let at = BOOT + 1_000;
    let mut begin_line = begin(33, at, "runs.exec", None);
    begin_line["run"] = json!("dev:session:boot:1");
    begin_line["call"] = json!("call-33");
    begin_line["txn"] = json!("txn-33");
    begin_line["token_id"] = json!("tok_33");
    let row = rows(&[begin_line], at + 100, BOOT)
        .into_iter()
        .next()
        .expect("a row exists");
    let wire = serde_json::to_value(&row).unwrap();
    let object = wire.as_object().expect("a row is an object");
    for field in ["run", "call", "txn", "actor"] {
        assert!(
            object.contains_key(field),
            "{field} is on the wire when present"
        );
    }
    assert_eq!(object["actor"]["kind"], json!("console"));
    assert_eq!(object["actor"]["token_id"], json!("tok_33"));
    // The console must not equate `actor.kind` (closed enum) with §4.1's `caller` field; the
    // device already emits `caller` separately from the audit transport.
    assert!(object.contains_key("caller"));
}

/// The only empty-state vocabulary is the closed E1–E7 set; there is no eighth key in either
/// owned source file. The literal is assembled so this test does not introduce the word it bans.
#[test]
fn empty_state_keys_are_a_closed_seven() {
    assert_eq!(EMPTY_STATE_KEYS.len(), 7);
    let keys: Vec<&str> = EMPTY_STATE_KEYS.iter().map(|(key, _)| *key).collect();
    assert_eq!(keys, ["E1", "E2", "E3", "E4", "E5", "E6", "E7"]);
    let values: std::collections::BTreeSet<&str> =
        EMPTY_STATE_KEYS.iter().map(|(_, value)| *value).collect();
    assert_eq!(values.len(), 7, "no key is a duplicate");
    let forbidden = format!("{}-key", 8);
    for source in [
        include_str!("../../activity.rs"),
        include_str!("../../mcp.rs"),
    ] {
        assert!(
            !source.contains(&forbidden),
            "no eighth empty-state key vocabulary"
        );
    }
    let eighth = format!("E{}", 8);
    assert!(!keys.contains(&eighth.as_str()));
}

/// 18 canonical kinds crosswalk to exactly 10 cards and 3 lifecycle states. The kind enum is
/// owned by the backend design; this module asserts its own closed halves of the invariant.
#[test]
fn crosswalk_closed_sets_hold_ten_cards_and_three_lifecycles() {
    assert_eq!(UI_CARDS.len(), 10);
    let cards: std::collections::BTreeSet<&str> = UI_CARDS.iter().copied().collect();
    assert_eq!(cards.len(), 10, "no card is a duplicate");
    assert_eq!(LIFECYCLES, ["recorded", "reported", "relayed"]);
    for tool in [
        "runs.exec",
        "runs.list",
        "terminal.write",
        "browser.open",
        "screen.capture",
        "files.write",
        "files.diff",
        "txn.begin",
        "goal.set",
        "state.get",
        "unknown.tool",
    ] {
        assert!(
            cards.contains(ui_card_for_tool(tool)),
            "{tool} maps outside the closed set"
        );
    }
    assert!(
        !cards.contains("all"),
        "`all` is a filter preset, not a card"
    );
    assert!(!cards.contains("agent"), "`agent` is not a canonical kind");
}

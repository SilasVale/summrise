//! The panel workspace's tests: the projection and adapter wire, the selection rules, the
//! rendered notes and evidence hooks, the bounded event lists and the controls.
//!
//! Split from `panel_workspace.rs`. It is the same module, `panel_workspace::tests`, moved to a
//! file; `use super::*;` still reaches the parent.

use super::*;
use crate::panel::{PanelFacts, SessionFacts, TxnFact};
use serde_json::json;

const AT: u64 = 1_761_566_400_000;
const TEST_BOOT: &str = "test-boot";

fn session(id: &str, alive: bool, last_call_at_ms: Option<u64>) -> SessionFacts {
    SessionFacts {
        kind: "pty".to_owned(),
        shell: "bash".to_owned(),
        id: id.to_owned(),
        holder: "the operator".to_owned(),
        goal: None,
        goal_by: None,
        open_txn: None,
        open_purpose: None,
        last_call: last_call_at_ms.map(|_| "terminal.write".to_owned()),
        last_call_at_ms,
        alive,
    }
}

fn txn(id: &str, session_id: &str, state: &str, started_at_ms: u64) -> TxnFact {
    TxnFact {
        id: id.to_owned(),
        session: Some(session_id.to_owned()),
        state: state.to_owned(),
        started_at_ms,
        retained: true,
        ..TxnFact::default()
    }
}

/// The same two facts in the contract's V1 shape: the Session-selection rule the workspace
/// projection calls is `activity_contract::select_session`, so its tests speak that type.
fn session_v1(
    id: &str,
    alive: bool,
    last_call_at_ms: Option<u64>,
    open_txn: Option<&str>,
) -> crate::activity_contract::SessionFactsV1 {
    crate::activity_contract::SessionFactsV1 {
        kind: "pty".to_owned(),
        shell: "bash".to_owned(),
        id: id.to_owned(),
        holder: "the operator".to_owned(),
        goal: None,
        goal_by: None,
        open_txn: open_txn.map(str::to_owned),
        open_purpose: open_txn.map(|_| "fixture work".to_owned()),
        last_call: last_call_at_ms.map(|_| "terminal.write".to_owned()),
        last_call_at_ms,
        alive,
    }
}

fn txn_v1(
    id: &str,
    session_id: &str,
    state: &str,
    started_at_ms: u64,
) -> crate::activity_contract::TxnFactV1 {
    crate::activity_contract::TxnFactV1 {
        id: id.to_owned(),
        purpose: "fixture work".to_owned(),
        author: "the operator".to_owned(),
        session: Some(session_id.to_owned()),
        work_session: None,
        state: state.to_owned(),
        reason: None,
        started_at_ms,
        ended_at_ms: None,
        calls: 1,
        failures: 0,
        refusals: 0,
        duration_ms: 0,
        retained: true,
    }
}

fn facts() -> PanelFacts {
    PanelFacts {
        version: "test".to_owned(),
        channel: "test".to_owned(),
        audit: Some(Vec::new()),
        audit_truncated: false,
        console_url: None,
        sessions: Vec::new(),
        txns: Vec::new(),
    }
}

#[test]
fn workspace_adapter_copies_only_contract_fields() {
    let mut facts = facts();
    facts.console_url = Some("https://console.test".to_owned());
    facts.sessions = vec![session("session-a", true, Some(AT))];
    facts.txns = vec![txn("txn-a", "session-a", "working", AT)];
    facts.audit = Some(vec![begin(
        1,
        AT,
        "terminal.write",
        Some("txn-a"),
        Some("session=session-a command=echo fixture"),
    )]);

    let wire = serde_json::to_value(workspace_facts(&facts, TEST_BOOT, AT)).unwrap();
    let fields: std::collections::BTreeSet<_> = wire
        .as_object()
        .expect("workspace facts object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        fields,
        std::collections::BTreeSet::from([
            "source_boot",
            "now_ms",
            "sessions",
            "txns",
            "audit",
            "audit_truncated",
        ])
    );
    assert_eq!(wire["source_boot"], TEST_BOOT);
    assert_eq!(wire["now_ms"], AT);
    assert!(!wire.to_string().contains("test-panel-token"));
    assert!(!wire.to_string().contains("https://console.test"));
    assert!(!wire.to_string().contains("/tmp/summrise-test"));
    for forbidden in [
        "panel_token",
        "data_dir",
        "token_file",
        "token_command",
        "mcp_endpoint",
        "console_url",
        "console_attempt",
        "version",
        "channel",
        "sha256",
        "pid",
        "state",
        "events",
    ] {
        assert!(wire.get(forbidden).is_none(), "{forbidden} leaked");
    }
}

fn work_txn(id: &str, work: &str, state: &str) -> TxnFact {
    TxnFact {
        id: id.to_owned(),
        purpose: "browser-only work".to_owned(),
        author: "the panel".to_owned(),
        work_session: Some(work.to_owned()),
        state: state.to_owned(),
        started_at_ms: AT,
        retained: true,
        ..TxnFact::default()
    }
}

#[test]
fn terminal_session_never_attaches_a_work_id() {
    let mut facts = facts();
    let work = "work-bee001-1";
    facts.txns = vec![work_txn("txn-w", work, "working")];
    let view = project(&facts, Some(work), WORKSPACE_EVENTS, TEST_BOOT);
    assert_eq!(view.selected_session.as_deref(), Some(work));
    assert_eq!(terminal_session(&view, Some(work)), None);
    assert_eq!(terminal_session(&view, None), None);
    assert_eq!(
        terminal_session(&view, Some("session-7")),
        Some("session-7".to_owned())
    );
}

#[test]
fn workspace_projection_exposes_only_minimal_v1_wire_fields() {
    let mut facts = facts();
    facts.audit = Some(vec![begin(
        1,
        AT,
        "files.write",
        None,
        Some("path=/tmp/notes.txt"),
    )]);

    let wire = serde_json::to_value(project(
        &facts,
        Some("machine"),
        WORKSPACE_EVENTS,
        TEST_BOOT,
    ))
    .unwrap();
    let fields: std::collections::BTreeSet<_> = wire
        .as_object()
        .expect("workspace object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        fields,
        std::collections::BTreeSet::from([
            "schema_version",
            "selected_session",
            "machine_work",
            "missing_session",
            "audit_unreadable",
            "sessions",
            "events",
            "counts",
            "truncated",
        ])
    );
    assert_eq!(wire["schema_version"], 1);

    let event = &wire["events"][0];
    let event_fields: std::collections::BTreeSet<_> = event
        .as_object()
        .expect("workspace event object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        event_fields,
        std::collections::BTreeSet::from([
            "id",
            "at_ms",
            "time",
            "tool",
            "group",
            "summary",
            "status",
            "session",
            "txn",
            "args",
            "outcome",
            "source_boot",
            "key",
        ])
    );
    assert_eq!(event["source_boot"], TEST_BOOT);
    assert_eq!(event["key"], "test-boot:1");
    assert!(!wire.to_string().contains("test-panel-token"));
    assert!(wire.get("panel_token").is_none());
    assert!(wire.get("data_dir").is_none());
    assert!(wire.get("token_file").is_none());
    assert!(wire.get("mcp_endpoint").is_none());
    assert!(wire.get("console_url").is_none());
}

/// Defensive truthfulness guard for a mixed snapshot: an empty note is only honest when the
/// window itself recorded no calls. Otherwise the (possibly empty) list and bounded note render.
#[test]
fn workspace_empty_note_is_suppressed_when_counts_disagree_with_zero_rows() {
    let facts = facts();
    let mut view = project(&facts, None, 50, TEST_BOOT);
    assert!(view.events.is_empty());
    assert_eq!(view.counts.calls, 0);
    view.truncated = true;

    let empty = activity(&facts, &view, None).into_string();
    assert!(empty.contains(r#"id="workspace-empty""#), "{empty}");

    view.counts.calls = 7;
    let inconsistent = activity(&facts, &view, None).into_string();
    assert!(
        !inconsistent.contains(r#"id="workspace-empty""#),
        "a positive count must not be described as an empty device: {inconsistent}"
    );
    assert!(
        inconsistent.contains(r#"<ol class="workspace-event-list""#),
        "the list still renders with zero rows: {inconsistent}"
    );
    assert!(
        inconsistent.contains("Newest 0 of 7 calls in this window."),
        "the bounded note explains the disagreement: {inconsistent}"
    );
    assert!(
        !inconsistent.contains("No call has been recorded on this machine."),
        "{inconsistent}"
    );
}

#[test]
fn workspace_selection_explicit_known_session_wins() {
    let sessions = vec![session_v1("session-a", true, Some(AT), None)];
    let txns = vec![txn_v1("txn-b", "session-b", "committed", AT + 1_000)];

    assert_eq!(
        crate::activity_contract::select_session(&sessions, &txns, Some("session-a")),
        Some("session-a".to_owned())
    );
}

#[test]
fn workspace_selection_unknown_session_selects_nothing() {
    let sessions = vec![session_v1("session-a", true, Some(AT), None)];
    let txns = Vec::new();

    assert_eq!(
        crate::activity_contract::select_session(&sessions, &txns, Some("session-missing")),
        None
    );
}

#[test]
fn workspace_selection_working_live_session_beats_newer_idle_session() {
    let sessions = vec![
        session_v1("session-working", true, Some(AT), Some("txn-working")),
        session_v1("session-idle", true, Some(AT + 60_000), None),
    ];
    let txns = vec![txn_v1("txn-working", "session-working", "working", AT)];

    assert_eq!(
        crate::activity_contract::select_session(&sessions, &txns, None),
        Some("session-working".to_owned())
    );
}

#[test]
fn workspace_selection_newest_live_session_wins_without_working_session() {
    let sessions = vec![
        session_v1("session-older", true, Some(AT), None),
        session_v1("session-newer", true, Some(AT + 1_000), None),
    ];

    assert_eq!(
        crate::activity_contract::select_session(&sessions, &[], None),
        Some("session-newer".to_owned())
    );
}

#[test]
fn workspace_selection_newest_transaction_only_session_wins_without_live_session() {
    let txns = vec![
        txn_v1("txn-older", "session-older", "committed", AT),
        txn_v1("txn-newer", "session-newer", "committed", AT + 1_000),
    ];

    assert_eq!(
        crate::activity_contract::select_session(&[], &txns, None),
        Some("session-newer".to_owned())
    );
}

#[test]
fn workspace_selection_machine_is_not_a_session() {
    let view = project(&facts(), Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);

    assert!(view.machine_work);
    assert_eq!(view.selected_session, None);
    assert!(!view.missing_session);
}

fn begin(id: u64, at: u64, tool: &str, txn: Option<&str>, args: Option<&str>) -> serde_json::Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "begin",
        "tool": tool,
        "decision": "allow",
        "transport": "panel",
        "txn": txn,
        "args": args,
    })
}

fn end(id: u64, at: u64, ok: bool, outcome: &str) -> serde_json::Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "end",
        "ok": ok,
        "outcome": outcome,
        "error_kind": if ok { None } else { Some("tool_failed") },
    })
}

#[test]
fn workspace_projection_browser_call_uses_its_transaction_session() {
    let mut facts = facts();
    facts.txns = vec![txn("txn-b", "session-b", "committed", AT)];
    facts.audit = Some(vec![begin(
        1,
        AT + 1_000,
        "browser.open",
        Some("txn-b"),
        Some("url=https://example.test"),
    )]);

    let view = project(&facts, Some("session-b"), WORKSPACE_EVENTS, TEST_BOOT);

    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].session.as_deref(), Some("session-b"));
    assert_eq!(view.events[0].txn.as_deref(), Some("txn-b"));
}

#[test]
fn workspace_projection_terminal_call_uses_its_session_argument() {
    let mut facts = facts();
    facts.sessions = vec![session("session-a", true, Some(AT))];
    facts.audit = Some(vec![begin(
        1,
        AT + 1_000,
        "terminal.write",
        None,
        Some("session=session-a command=echo-ready"),
    )]);

    let view = project(&facts, Some("session-a"), WORKSPACE_EVENTS, TEST_BOOT);

    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].session.as_deref(), Some("session-a"));
}

#[test]
fn workspace_projection_unscoped_file_call_appears_only_in_machine_work() {
    let mut facts = facts();
    facts.sessions = vec![session("session-a", true, Some(AT))];
    facts.audit = Some(vec![begin(
        1,
        AT + 1_000,
        "files.write",
        None,
        Some("path=/tmp/notes.txt"),
    )]);

    let session_view = project(&facts, Some("session-a"), WORKSPACE_EVENTS, TEST_BOOT);
    let machine_view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);

    assert!(session_view.events.is_empty());
    assert_eq!(machine_view.events.len(), 1);
    assert_eq!(machine_view.events[0].session, None);
}

#[test]
fn workspace_projection_working_transaction_survives_missing_declaration_row() {
    let mut working = session("session-a", true, None);
    working.open_txn = Some("txn-working".to_owned());
    let mut facts = facts();
    facts.sessions = vec![working];
    facts.txns = vec![txn("txn-working", "session-a", "working", AT)];
    facts.audit = Some(vec![begin(
        1,
        AT + 1_000,
        "browser.open",
        Some("txn-working"),
        Some("url=https://example.test"),
    )]);

    let view = project(&facts, None, WORKSPACE_EVENTS, TEST_BOOT);

    assert_eq!(view.selected_session.as_deref(), Some("session-a"));
    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].session.as_deref(), Some("session-a"));
}

#[test]
fn workspace_projection_session_states_are_derived_from_live_and_recorded_facts() {
    let mut working = session("session-working", true, None);
    working.open_txn = Some("txn-working".to_owned());
    let mut facts = facts();
    facts.sessions = vec![
        session("session-created", true, None),
        working,
        session("session-idle", true, Some(AT)),
    ];
    facts.txns = vec![
        txn("txn-working", "session-working", "working", AT),
        txn("txn-closed", "session-closed", "committed", AT + 1_000),
    ];

    let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    let state = |id: &str| {
        view.sessions
            .iter()
            .find(|session| session.id == id)
            .map(|session| session.state.as_str())
    };

    assert_eq!(state("session-working"), Some("working"));
    assert_eq!(state("session-created"), Some("created"));
    assert_eq!(state("session-idle"), Some("idle"));
    assert_eq!(state("session-closed"), Some("closed"));
}

#[test]
fn workspace_projection_excludes_polling_reads_but_keeps_visible_actions() {
    let visible = [
        "terminal.create",
        "terminal.write",
        "terminal.close",
        "browser.open",
        "browser.navigate",
        "browser.close",
        "browser.shutdown",
    ];
    let polling = [
        "terminal.read",
        "terminal.resize",
        "browser.cast",
        "browser.screenshot",
    ];
    let mut facts = facts();
    let mut audit = Vec::new();
    for (index, tool) in visible.iter().chain(polling.iter()).enumerate() {
        audit.push(begin(
            index as u64 + 1,
            AT + index as u64 * 1_000,
            tool,
            None,
            None,
        ));
    }
    facts.audit = Some(audit);

    let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    let mut tools: Vec<&str> = view
        .events
        .iter()
        .map(|event| event.tool.as_str())
        .collect();
    let mut expected = visible;
    tools.sort_unstable();
    expected.sort_unstable();

    assert_eq!(tools, expected);
}

#[test]
fn workspace_projection_orders_caps_and_counts_the_whole_filtered_window() {
    let mut facts = facts();
    let mut audit = Vec::new();
    for id in 1..=55u64 {
        let mut row = begin(id, AT + id * 1_000, "files.write", None, None);
        let denied = id % 7 == 0;
        if denied {
            row["decision"] = json!("deny");
        }
        audit.push(row);
        if !denied {
            let ok = id % 10 != 0;
            audit.push(end(id, AT + id * 1_000 + 1, ok, "done"));
        }
    }
    facts.audit = Some(audit);

    let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    let page = project(&facts, Some("machine"), 2, TEST_BOOT);

    assert_eq!(view.events.len(), 50);
    assert_eq!(view.events.first().map(|event| event.id), Some(55));
    assert_eq!(view.events.last().map(|event| event.id), Some(6));
    assert_eq!(view.counts.calls, 55);
    assert_eq!(view.counts.failures, 5);
    assert_eq!(view.counts.refusals, 7);
    assert!(view.truncated);
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.counts, view.counts);
    assert!(page.truncated);
}

#[test]
fn workspace_projection_running_call_updates_to_failed_without_changing_id() {
    let mut facts = facts();
    facts.audit = Some(vec![begin(
        1,
        AT + 1_000,
        "files.write",
        None,
        Some("path=/tmp/notes.txt"),
    )]);

    let running = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    assert_eq!(running.events.len(), 1);
    assert_eq!(running.events[0].status, "running");
    let running_wire = serde_json::to_value(&running).unwrap();
    assert_eq!(running_wire["schema_version"], 1);
    assert_eq!(running_wire["events"][0]["source_boot"], TEST_BOOT);
    assert_eq!(running_wire["events"][0]["key"], "test-boot:1");

    facts
        .audit
        .as_mut()
        .unwrap()
        .push(end(1, AT + 2_000, false, "exit status 1"));
    let failed = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    assert_eq!(failed.events.len(), 1);
    assert_eq!(failed.events[0].id, running.events[0].id);
    assert_eq!(failed.events[0].status, "failed");
    assert_eq!(failed.events[0].outcome, "exit status 1");
    let failed_wire = serde_json::to_value(&failed).unwrap();
    assert_eq!(failed_wire["events"][0]["source_boot"], TEST_BOOT);
    assert_eq!(
        failed_wire["events"][0]["key"],
        running_wire["events"][0]["key"]
    );

    let mut denied = begin(2, AT + 3_000, "files.write", None, None);
    denied["decision"] = json!("deny");
    facts.audit.as_mut().unwrap().push(denied);
    let refused = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    let event = refused
        .events
        .iter()
        .find(|event| event.id == 2)
        .expect("the denied call remains visible");
    assert_eq!(event.status, "refused");
    assert_eq!(refused.counts.refusals, 1);
}

#[test]
fn workspace_projection_uses_natural_summaries_without_inventing_unknown_actions() {
    let mut facts = facts();
    facts.audit = Some(vec![
        begin(
            1,
            AT + 1_000,
            "browser.open",
            None,
            Some("url=https://example.test/docs"),
        ),
        begin(2, AT + 2_000, "browser.eval", None, None),
        begin(3, AT + 3_000, "terminal.write", None, None),
        begin(4, AT + 4_000, "mystery.tool", None, None),
    ]);

    let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    let summary = |tool: &str| {
        view.events
            .iter()
            .find(|event| event.tool == tool)
            .map(|event| event.summary.as_str())
    };

    assert_eq!(
        summary("browser.open"),
        Some("Opened https://example.test/docs")
    );
    assert_eq!(summary("browser.eval"), Some("Operated a browser page"));
    assert_eq!(summary("terminal.write"), Some("Typed into a terminal"));
    assert_eq!(summary("mystery.tool"), Some("mystery.tool"));
}

#[test]
fn workspace_projection_session_for_row_never_guesses_from_nonterminal_args() {
    let txns = vec![txn("txn-b", "session-b", "committed", AT)];
    let browser = begin(
        1,
        AT,
        "browser.open",
        Some("txn-b"),
        Some("url=https://example.test"),
    );
    let terminal = begin(
        2,
        AT,
        "terminal.write",
        None,
        Some("session=session-a command=echo-ready"),
    );
    let file = begin(
        3,
        AT,
        "files.write",
        None,
        Some("session=session-a path=/tmp/notes.txt"),
    );
    let declaration = begin(4, AT, "txn.begin", Some("txn-b"), None);

    assert_eq!(
        session_for_row(&browser, &txns).as_deref(),
        Some("session-b")
    );
    assert_eq!(
        session_for_row(&terminal, &txns).as_deref(),
        Some("session-a")
    );
    assert_eq!(session_for_row(&file, &txns), None);
    assert_eq!(session_for_row(&declaration, &txns), None);

    assert_eq!(
        activity_contract::session_for_row(&browser, &txns).as_deref(),
        Some("session-b")
    );
}

#[test]
fn workspace_projection_browser_open_consumes_real_audit_url_summary() {
    let args = json!({
        "url": "https://user:password@example.test/docs?token=secret#fragment"
    });
    let audit_summary =
        crate::mcp::summarize_args("browser.open", args.as_object().expect("object"))
            .expect("the real audit producer summarizes a Browser URL");
    assert_eq!(audit_summary, "url=https://example.test/docs");

    let mut facts = facts();
    facts.audit = Some(vec![begin(
        1,
        AT + 1_000,
        "browser.open",
        None,
        Some(&audit_summary),
    )]);
    let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);

    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].summary, "Opened https://example.test/docs");
    assert_eq!(view.events[0].args, "url=https://example.test/docs");
}

#[test]
fn workspace_projection_unreadable_audit_is_not_an_empty_audit() {
    let mut facts = facts();
    facts.audit = None;
    let unreadable = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    assert!(unreadable.audit_unreadable);
    assert!(unreadable.events.is_empty());

    facts.audit = Some(Vec::new());
    let empty = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
    assert!(!empty.audit_unreadable);
    assert!(empty.events.is_empty());
}

#[test]
fn workspace_projection_unknown_session_is_explicitly_missing() {
    let mut facts = facts();
    facts.sessions = vec![session("session-a", true, Some(AT))];
    facts.audit = Some(vec![begin(1, AT, "files.write", None, None)]);

    let view = project(&facts, Some("session-missing"), WORKSPACE_EVENTS, TEST_BOOT);

    assert!(view.missing_session);
    assert!(!view.machine_work);
    assert_eq!(view.selected_session, None);
    assert!(view.events.is_empty());
    assert_eq!(view.counts, WorkspaceCounts::default());
    assert_eq!(serde_json::to_value(&view).unwrap()["schema_version"], 1);
}

#[test]
fn disabled_end_work_session_uses_the_measured_disabled_pair() {
    let end = rule("#session-end:disabled");
    assert!(end.contains("color:var(--disabled-fg)"), "{end}");
    assert!(end.contains("background:var(--disabled-bg)"), "{end}");
}

/// One rule by its exact opening selector, out of this surface's component sheet.
fn rule(selector: &str) -> String {
    let needle = format!("{selector} {{");
    let at = WORKSPACE_COMPONENTS
        .find(&needle)
        .unwrap_or_else(|| panic!("the sheet styles {selector}"));
    let open = at + needle.len() - 1;
    let close = WORKSPACE_COMPONENTS[open..]
        .find('}')
        .expect("the rule closes")
        + open;
    WORKSPACE_COMPONENTS[at..=close].to_owned()
}

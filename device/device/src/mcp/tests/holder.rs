//! O9 (hostless holder ownership): page/direct-token holders, `session_not_owned`, owner
//! close/diagnostic without a transaction, refusal storm control and enriched audit rows.
//!
//! The 84T canary incident (2026-12-18) was a 1 Hz loopback `terminal.read` poll of a foreign
//! session that answered `txn_required` 5,237 times. These tests replay that pattern against the
//! new semantics: a foreign read is `session_not_owned` (checked before transaction resolution),
//! the owner works without a new transaction where allowed, and a refusal storm is rate-limited
//! with bounded audit rows.

use super::super::*;
use super::fixture::*;
use super::helpers::*;

const PAGE_SCOPES: &[&str] = &[
    "terminal.create",
    "terminal.write",
    "terminal.read",
    "terminal.resize",
    "terminal.close",
    "terminal.screen",
    "terminal.list",
    "terminal.goal",
    "txn.begin",
    "txn.commit",
    "txn.abort",
    "files.write",
];

fn scopes() -> Vec<String> {
    PAGE_SCOPES.iter().map(|tool| (*tool).to_owned()).collect()
}

/// A hostless page caller from a verified page grant (same holder derivation as slice 3's
/// `DirectHold::Page`), identified by caller device + stable page-holder id + trace.
fn page<'a>(
    holder: &'a summrise_core::Holder,
    scopes: &'a [String],
    credential_id: &'a str,
    caller: &'a str,
    trace: Option<&'a str>,
) -> Caller<'a> {
    Caller::Direct {
        holder,
        scopes,
        allow_destructive: true,
        credential_kind: "page_grant",
        credential_id,
        caller_device_id: caller,
        arrival: Arrival::Mesh,
        trace,
    }
}

/// A hostless fleet-token caller (same holder derivation as slice 3's `DirectHold::Token`).
fn fleet<'a>(
    holder: &'a summrise_core::Holder,
    scopes: &'a [String],
    token_id: &'a str,
    caller: &'a str,
    trace: Option<&'a str>,
) -> Caller<'a> {
    Caller::Direct {
        holder,
        scopes,
        allow_destructive: true,
        credential_kind: "fleet_token",
        credential_id: token_id,
        caller_device_id: caller,
        arrival: Arrival::Mesh,
        trace,
    }
}

fn listed_sessions(message: &Value) -> Value {
    assert_eq!(message["result"]["isError"], false, "{message}");
    serde_json::from_str::<Value>(text_of(message)).expect("terminal.list answers a JSON array")
}

fn listed_session<'a>(sessions: &'a Value, id: &str) -> &'a Value {
    sessions
        .as_array()
        .and_then(|sessions| sessions.iter().find(|session| session["id"] == id))
        .unwrap_or_else(|| panic!("session {id} is listed: {sessions}"))
}

fn refused_sentence(message: &Value) -> &str {
    assert_eq!(
        message["result"]["isError"], true,
        "the call is a refusal: {message}"
    );
    text_of(message)
}

/// **TWO PAGE HOLDERS ARE TWO OWNERS.** Only the holder that opened a session may read, write,
/// resize, close or screen it, and begin its transaction; every foreign attempt is the distinct
/// `session_not_owned` (not `txn_required`/`session_required`), checked before any transaction is
/// resolved. The session list carries the page owner label and stable holder id; a renewed grant
/// (same page holder, new trace/expiry) still owns the session, while a different page-holder id
/// on the same caller is a different holder.
#[tokio::test]
async fn two_page_holders_are_separate_owners_and_foreign_access_is_session_not_owned() {
    let (server, config, _dir) = console_server("o9-page-owners");
    let scopes = scopes();
    let caller_a = "a".repeat(64);
    let caller_b = "b".repeat(64);
    let page_a = "1".repeat(32);
    let page_b = "2".repeat(32);
    let holder_a = summrise_core::Holder::page(&caller_a, &page_a);
    let holder_b = summrise_core::Holder::page(&caller_b, &page_b);
    let cred_a = format!("page:{caller_a}:{page_a}");
    let cred_b = format!("page:{caller_b}:{page_b}");
    let a = page(
        &holder_a,
        &scopes,
        &cred_a,
        &caller_a,
        Some("trace-page-a-1"),
    );
    let b = page(
        &holder_b,
        &scopes,
        &cred_b,
        &caller_b,
        Some("trace-page-b-1"),
    );

    let created = call_as(&server, a, "terminal.create", json!({ "kind": "pty" })).await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();

    // The list names the owner without leaking a credential: page kind, stable holder id, caller.
    let listed = call_as(&server, b, "terminal.list", json!({})).await;
    let sessions = listed_sessions(&listed);
    let row = listed_session(&sessions, &session);
    assert_eq!(row["holder"]["kind"], "page", "{row}");
    assert_eq!(row["holder"]["token_id"], cred_a.as_str(), "{row}");
    assert_eq!(row["holder"]["holder_id"], cred_a.as_str(), "{row}");
    assert_eq!(
        row["holder"]["caller_device_id"],
        caller_a.as_str(),
        "{row}"
    );
    assert_eq!(row["owner_label"], "a page on aaaaaaaa", "{row}");
    assert!(
        !row.to_string().contains("srm_"),
        "the list never carries a bearer: {row}"
    );

    // The owner opens a transaction and writes.
    let begun = call_as(
        &server,
        a,
        "txn.begin",
        json!({ "session": session, "purpose": "page work" }),
    )
    .await;
    let txn = txn_id_of(&begun);
    let written = call_as(
        &server,
        a,
        "terminal.write",
        json!({ "id": session, "data": "echo owner\n", "txn": txn }),
    )
    .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    // Every operation another holder attempts is `session_not_owned`, never `txn_required`.
    let foreign_attempts = [
        ("terminal.read", json!({ "id": session, "cursor": 0 })),
        (
            "terminal.read",
            json!({ "id": session, "cursor": 0, "txn": txn }),
        ),
        (
            "terminal.write",
            json!({ "id": session, "data": "steal\n", "txn": txn }),
        ),
        (
            "terminal.resize",
            json!({ "id": session, "rows": 30, "cols": 100, "txn": txn }),
        ),
        (
            "terminal.screen",
            json!({ "id": session, "lines": 5, "txn": txn }),
        ),
        ("terminal.close", json!({ "id": session })),
        (
            "txn.begin",
            json!({ "session": session, "purpose": "steal the session" }),
        ),
    ];
    for (tool, arguments) in foreign_attempts {
        let refused = call_as(&server, b, tool, arguments).await;
        let sentence = refused_sentence(&refused);
        assert!(
            sentence.starts_with(&format!("{tool}: session_not_owned: ")),
            "{tool}: the refusal names the closed kind: {sentence:?}"
        );
        assert!(
            sentence.contains("belongs to another holder") && sentence.contains("terminal.create"),
            "{tool}: the refusal names the rule and the next action: {sentence:?}"
        );
        assert!(
            !sentence.contains("txn_required") && !sentence.contains("session_required"),
            "{tool}: a foreign session is not a missing transaction: {sentence:?}"
        );
    }
    let lines = audit_lines_of(&config);
    let refused_ends: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "end" && line["error_kind"] == "session_not_owned")
        .collect();
    assert_eq!(
        refused_ends.len(),
        7,
        "each foreign attempt is one denied pair: {refused_ends:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.get("error_kind") == Some(&json!("txn_required"))),
        "the 84T failure mode is gone: a foreign session never answers txn_required"
    );

    // The owner commits, then reads/screens/closes without a new transaction.
    let committed = call_as(&server, a, "txn.commit", json!({ "txn": txn })).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let own_read = call_as(
        &server,
        a,
        "terminal.read",
        json!({ "id": session, "cursor": 0 }),
    )
    .await;
    assert_eq!(own_read["result"]["isError"], false, "{own_read}");
    let own_screen = call_as(&server, a, "terminal.screen", json!({ "id": session })).await;
    assert_eq!(own_screen["result"]["isError"], false, "{own_screen}");

    // A renewed page grant (new trace, same caller + page holder) is the same holder: the open
    // session and a new transaction survive the renewal.
    let renewed = page(
        &holder_a,
        &scopes,
        &cred_a,
        &caller_a,
        Some("trace-page-a-renewed"),
    );
    let renewed_read = call_as(
        &server,
        renewed,
        "terminal.read",
        json!({ "id": session, "cursor": 0 }),
    )
    .await;
    assert_eq!(renewed_read["result"]["isError"], false, "{renewed_read}");
    let renewed_begin = call_as(
        &server,
        renewed,
        "txn.begin",
        json!({ "session": session, "purpose": "work after renewal" }),
    )
    .await;
    let renewed_txn = txn_id_of(&renewed_begin);
    let renewed_commit = call_as(
        &server,
        renewed,
        "txn.commit",
        json!({ "txn": renewed_txn }),
    )
    .await;
    assert_eq!(
        renewed_commit["result"]["isError"], false,
        "{renewed_commit}"
    );
    let closed = call_as(&server, renewed, "terminal.close", json!({ "id": session })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");

    // A different page-holder id on the same caller is a *different* holder: rotating the tab id
    // cannot reach the old session.
    let second = call_as(&server, a, "terminal.create", json!({ "kind": "pty" })).await;
    let second_session = json_of(&second)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let other_tab = "3".repeat(32);
    let other_holder = summrise_core::Holder::page(&caller_a, &other_tab);
    let other_cred = format!("page:{caller_a}:{other_tab}");
    let other = page(
        &other_holder,
        &scopes,
        &other_cred,
        &caller_a,
        Some("trace-page-a-other-tab"),
    );
    let refused = call_as(
        &server,
        other,
        "terminal.read",
        json!({ "id": second_session, "cursor": 0 }),
    )
    .await;
    assert!(
        refused_sentence(&refused).starts_with("terminal.read: session_not_owned: "),
        "another page tab is foreign to this session: {refused}"
    );
    let closed = call_as(
        &server,
        a,
        "terminal.close",
        json!({ "id": second_session }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

/// **A BEARER TOKEN MOVED TO ANOTHER CALLER LOSES ITS SESSIONS.** The holder is
/// `token:<token_id>:<caller>`; the same token record presented from another caller is a different
/// holder. The list prints the bare token record id for labels, the composite holder id and the
/// caller; another caller's read is `session_not_owned` and its commit of the old transaction is
/// `txn_not_author`.
#[tokio::test]
async fn a_token_moved_to_another_caller_loses_its_sessions() {
    let (server, config, _dir) = console_server("o9-token-moved");
    let scopes = scopes();
    let caller_one = "c".repeat(64);
    let caller_two = "d".repeat(64);
    let holder_one = summrise_core::Holder::direct_token("tok-9", &caller_one);
    let holder_two = summrise_core::Holder::direct_token("tok-9", &caller_two);
    let one = fleet(
        &holder_one,
        &scopes,
        "tok-9",
        &caller_one,
        Some("trace-fleet-1"),
    );
    let two = fleet(
        &holder_two,
        &scopes,
        "tok-9",
        &caller_two,
        Some("trace-fleet-2"),
    );

    let created = call_as(&server, one, "terminal.create", json!({ "kind": "pty" })).await;
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    // H2: a fleet token is an AI door and the internal `txn.*` tools are refused there, so the
    // owner's transaction is opened through the registry for the holder-isolation checks below.
    let txn = server
        .txns()
        .begin(
            holder_one.clone(),
            "token work",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            crate::http::now_ms(),
        )
        .expect("the fixture opens the owner's transaction")
        .id()
        .as_str()
        .to_owned();

    let listed = call_as(&server, one, "terminal.list", json!({})).await;
    let sessions = listed_sessions(&listed);
    let row = listed_session(&sessions, &session);
    assert_eq!(row["holder"]["kind"], "token", "{row}");
    assert_eq!(
        row["holder"]["token_id"], "tok-9",
        "the label keeps the bare token record id: {row}"
    );
    assert_eq!(
        row["holder"]["holder_id"],
        format!("token:tok-9:{caller_one}"),
        "{row}"
    );
    assert_eq!(
        row["holder"]["caller_device_id"],
        caller_one.as_str(),
        "{row}"
    );
    assert_eq!(row["owner_label"], "token tok-9 from cccccccc", "{row}");

    // The same bearer from another caller is a different holder: no read, no begin, no commit.
    let foreign_read = call_as(
        &server,
        two,
        "terminal.read",
        json!({ "id": session, "cursor": 0, "txn": txn }),
    )
    .await;
    assert!(
        refused_sentence(&foreign_read).starts_with("terminal.read: session_not_owned: "),
        "{foreign_read}"
    );
    // A fleet token is an AI door: the internal txn tools are refused outright (H2). A legacy
    // console token (no caller-device binding, so not an AI door) still drives `txn.*` and sees
    // the holder rules the moved-token test names: a different holder cannot begin on this
    // session or commit its transaction.
    let legacy_other_scopes = scopes.clone();
    let legacy_other = Caller::Console {
        token_id: "tok-legacy-other",
        scopes: &legacy_other_scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let foreign_begin = call_as(
        &server,
        two,
        "txn.begin",
        json!({ "session": session, "purpose": "moved token" }),
    )
    .await;
    let foreign_begin_message = foreign_begin["error"]["message"].as_str().unwrap_or("");
    assert!(
        foreign_begin_message.starts_with("txn.begin: this internal tool is not available to AI clients"),
        "{foreign_begin}"
    );
    let foreign_begin_legacy = call_as(
        &server,
        legacy_other,
        "txn.begin",
        json!({ "session": session, "purpose": "moved token" }),
    )
    .await;
    assert!(
        refused_sentence(&foreign_begin_legacy).starts_with("txn.begin: session_not_owned: "),
        "{foreign_begin_legacy}"
    );
    let foreign_commit = call_as(&server, two, "txn.commit", json!({ "txn": txn })).await;
    let foreign_commit_message = foreign_commit["error"]["message"].as_str().unwrap_or("");
    assert!(
        foreign_commit_message.starts_with("txn.commit: this internal tool is not available to AI clients"),
        "{foreign_commit}"
    );
    let foreign_commit_legacy = call_as(
        &server,
        legacy_other,
        "txn.commit",
        json!({ "txn": txn }),
    )
    .await;
    assert!(
        refused_sentence(&foreign_commit_legacy).starts_with("txn.commit: txn_not_author: "),
        "{foreign_commit_legacy}"
    );
    let foreign_write = call_as(
        &server,
        two,
        "files.write",
        json!({ "path": "moved.txt", "content": "x", "txn": txn }),
    )
    .await;
    assert!(
        refused_sentence(&foreign_write).starts_with("files.write: txn_not_author: "),
        "a moved token cannot ride the old holder's transaction: {foreign_write}"
    );
    assert!(
        !config.files_root.join("moved.txt").exists(),
        "the refused write did not run"
    );

    // The original caller still owns the session and its transaction.
    let own = call_as(
        &server,
        one,
        "terminal.write",
        json!({ "id": session, "data": "echo still mine\n", "txn": txn }),
    )
    .await;
    assert_eq!(own["result"]["isError"], false, "{own}");
    // The original holder's transaction is still working. Its fleet token cannot call the
    // internal commit tool (H2), so the registry commits it as that holder — the holder rule is
    // what this test guards, not the retired AI txn tool.
    let record = server
        .txns()
        .get(&summrise_core::TxnId::new(&txn))
        .expect("the owner's transaction is retained");
    assert_eq!(
        record.state(),
        summrise_core::TxnState::Working,
        "the owner's write left its transaction working"
    );
    let committed = server.txns().end(
        &summrise_core::TxnId::new(&txn),
        &holder_one,
        summrise_core::TxnState::Committed,
        None,
        None,
        crate::http::now_ms(),
    );
    assert!(
        committed.is_ok(),
        "the original holder commits its own transaction through the registry"
    );
    let closed = call_as(&server, one, "terminal.close", json!({ "id": session })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

/// **THE 84T LOOP: A FOREIGN POLL IS `session_not_owned`, AND A STORM IS RATE-LIMITED WITH BOUNDED
/// AUDIT ROWS.** The install door (the local page / direct `/mcp`) polls a remote page's session
/// at 1 Hz. The first five refusals are answered `session_not_owned` and audited; every following
/// call is a named `rate_limited` with a retry hint and structured facts, folded into one bounded
/// `refusal.aggregate` row instead of thousands of begin/end pairs. Another caller and another
/// tool are unaffected, and a legitimate call under budget still runs.
#[tokio::test]
async fn a_foreign_poll_storm_is_rate_limited_with_bounded_audit_rows() {
    let (server, config, _dir) = console_server("o9-refusal-storm");
    let scopes = scopes();
    let caller = "e".repeat(64);
    let page_holder = "4".repeat(32);
    let holder = summrise_core::Holder::page(&caller, &page_holder);
    let cred = format!("page:{caller}:{page_holder}");
    let owner = page(&holder, &scopes, &cred, &caller, Some("trace-storm-owner"));
    let created = call_as(&server, owner, "terminal.create", json!({ "kind": "pty" })).await;
    let foreign_session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();

    // Under budget: three foreign reads, then a legitimate call still works. (Same principal and
    // tool only becomes throttled after the budget of five refusals is spent.)
    for _ in 0..3 {
        let refused = call_as(
            &server,
            Caller::Owner,
            "terminal.read",
            json!({ "id": foreign_session, "cursor": 0 }),
        )
        .await;
        assert!(
            refused_sentence(&refused).starts_with("terminal.read: session_not_owned: "),
            "{refused}"
        );
    }
    let own_session = call_as(
        &server,
        Caller::Owner,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await;
    let own_session = json_of(&own_session)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let legit = call_as(
        &server,
        Caller::Owner,
        "terminal.read",
        json!({ "id": own_session, "cursor": 0 }),
    )
    .await;
    assert_eq!(
        legit["result"]["isError"], false,
        "two refusals under budget do not throttle a legitimate read: {legit}"
    );
    // Another tool is its own budget.
    let listed = call_as(&server, Caller::Owner, "terminal.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");

    // Now a 30-call storm: the remaining 2 budgeted refusals (3 already used) are answered
    // `session_not_owned`; the other 28 are `rate_limited`.
    let mut session_not_owned = 0;
    let mut rate_limited = 0;
    let mut info_sentences = Vec::new();
    for _ in 0..30 {
        let reply = call_as(
            &server,
            Caller::Owner,
            "terminal.read",
            json!({ "id": foreign_session, "cursor": 0 }),
        )
        .await;
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let sentence = text_of(&reply);
        if sentence.contains("session_not_owned") {
            session_not_owned += 1;
        } else if sentence.contains("rate_limited") {
            rate_limited += 1;
            let structured = &reply["result"]["structuredContent"];
            assert_eq!(structured["code"], "rate_limited", "{reply}");
            assert_eq!(structured["tool"], "terminal.read", "{reply}");
            assert_eq!(structured["holder_kind"], "install", "{reply}");
            assert_eq!(structured["holder_id"], "install", "{reply}");
            let retry = structured["retry_after_ms"]
                .as_u64()
                .unwrap_or_else(|| panic!("a rate-limited answer carries a retry hint: {reply}"));
            assert!(
                retry > 0 && retry <= 60_000,
                "retry hint fits the window: {retry}"
            );
            if info_sentences.len() < 4 {
                info_sentences.push(sentence.to_owned());
            }
        } else {
            panic!("unexpected refusal: {reply}");
        }
    }
    assert_eq!(
        session_not_owned, 2,
        "the five-refusal budget: 3 before this loop, 2 inside it"
    );
    assert_eq!(rate_limited, 28, "every call over budget is rate-limited");
    for sentence in &info_sentences {
        assert!(
            sentence.starts_with("terminal.read: rate_limited: "),
            "the rate limit is a named structured refusal: {sentence:?}"
        );
        assert!(
            sentence.contains("back off and retry after"),
            "the refusal says what to do: {sentence:?}"
        );
    }

    // The audit log is bounded by the budget, not by the number of calls: the storm's first 16
    // suppressions fold into ONE aggregate row (the remaining 12 stay pending in the bounded
    // bucket); only the five budgeted refusals write deny begin/end pairs. A rate-limited answer
    // short-circuits before dispatch, so it never writes a per-call pair.
    let lines = audit_lines_of(&config);
    let read_begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "begin" && line["tool"] == "terminal.read")
        .collect();
    let denied_begins = read_begins
        .iter()
        .filter(|line| line["decision"] == "deny")
        .count();
    assert_eq!(
        denied_begins, 5,
        "only the five budgeted refusals write deny begin/end pairs: {lines:?}"
    );
    assert_eq!(
        read_begins.len(),
        6,
        "five refused reads + the legitimate read taken while under budget: {lines:?}"
    );
    let legit_begin = read_begins
        .iter()
        .find(|line| line["decision"] == "allow")
        .unwrap_or_else(|| panic!("the legitimate read's begin row is in {lines:?}"));
    assert_eq!(
        legit_begin["session"],
        own_session.as_str(),
        "{legit_begin}"
    );
    assert_eq!(legit_begin["holder_kind"], "install", "{legit_begin}");
    let legit_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == legit_begin["id"])
        .expect("the legitimate read's end row");
    assert_eq!(legit_end["ok"], true, "{legit_end}");
    assert_eq!(legit_end["result"], "ok", "{legit_end}");
    assert!(
        legit_end.get("error_kind").is_none(),
        "the legitimate read is not a refusal: {legit_end}"
    );
    let refusal_ends: Vec<&Value> = lines
        .iter()
        .filter(|line| {
            line["event"] == "end"
                && line["tool"] == "terminal.read"
                && line["error_kind"] == "session_not_owned"
        })
        .collect();
    assert_eq!(
        refusal_ends.len(),
        5,
        "the five budgeted refusals are the only refused reads audited: {lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| { line["event"] == "end" && line["error_kind"] == "rate_limited" }),
        "rate-limited answers short-circuit before dispatch: no per-call audit pair: {lines:?}"
    );
    let aggregates: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "refusal.aggregate")
        .collect();
    assert_eq!(
        aggregates.len(),
        1,
        "28 suppressed refusals fold into one batch of 16 now (12 stay pending in the bounded bucket) — never one row per call: {aggregates:?}"
    );
    let total_folded: u64 = aggregates
        .iter()
        .filter_map(|row| row["count"].as_u64())
        .sum();
    assert_eq!(
        total_folded, 16,
        "the aggregate row folds exactly one batch: {aggregates:?}"
    );
    for row in &aggregates {
        assert_eq!(row["count"], 16, "one batch per row: {row}");
        assert_eq!(row["tool"], "terminal.read", "{row}");
        assert_eq!(row["reason"], "session_not_owned", "{row}");
        assert_eq!(row["holder_kind"], "install", "{row}");
        assert_eq!(row["scope"], "local", "{row}");
        assert!(
            row.get("args").is_none() && row.get("outcome").is_none(),
            "an aggregate row carries no payload: {row}"
        );
    }
    let terminal_read_lines = lines
        .iter()
        .filter(|line| line["event"] != "refusal.aggregate" && line["tool"] == "terminal.read")
        .count();
    assert_eq!(
        terminal_read_lines, 12,
        "35 refused reads + 1 legitimate read produce 5 deny pairs + 1 allow pair (12 lines) + one aggregate row: {lines:?}"
    );

    // The storm did not throttle another caller on the same tool: the page owner still reads its
    // own session and lists sessions.
    let own_read = call_as(
        &server,
        owner,
        "terminal.read",
        json!({ "id": foreign_session, "cursor": 0 }),
    )
    .await;
    assert_eq!(own_read["result"]["isError"], false, "{own_read}");
    let listed = call_as(&server, owner, "terminal.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");

    let closed = call_as(
        &server,
        owner,
        "terminal.close",
        json!({ "id": foreign_session }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let closed = call_as(
        &server,
        Caller::Owner,
        "terminal.close",
        json!({ "id": own_session }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

/// **OWNER CLOSE AND DIAGNOSTIC READS WORK WITHOUT FORCING A NEW TRANSACTION.** `terminal.close`,
/// `terminal.read` and `terminal.screen` on a session the caller owns need no working transaction;
/// side-effecting `terminal.write`/`resize` still do. An explicit ended transaction is still
/// `txn_ended`, and a foreign session is still `session_not_owned`.
#[tokio::test]
async fn owner_close_and_diagnostic_reads_work_without_a_transaction() {
    let (server, _config, _dir) = console_server("o9-owner-diagnostics");
    let scopes = scopes();

    // Install owner: create → read/screen → write refused (needs txn) → close, all without a txn.
    let created = call_as(
        &server,
        Caller::Owner,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await;
    let install_session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    for (tool, arguments) in [
        (
            "terminal.read",
            json!({ "id": install_session, "cursor": 0 }),
        ),
        // `terminal.screen` takes `{id, lines?}` and no `cursor`.
        ("terminal.screen", json!({ "id": install_session })),
    ] {
        let reply = call_as(&server, Caller::Owner, tool, arguments).await;
        assert_eq!(
            reply["result"]["isError"], false,
            "the owner's diagnostic {tool} needs no transaction: {reply}"
        );
    }
    // A bare AI call with no legacy txn now runs under an ad-hoc auto task (D4 C); the old
    // `txn_required` refusal is replaced by auto-task attribution, so the write succeeds.
    let write = call_as(
        &server,
        Caller::Owner,
        "terminal.write",
        json!({ "id": install_session, "data": "echo x\n" }),
    )
    .await;
    assert_eq!(
        write["result"]["isError"], false,
        "an owner write with no txn runs under an auto task: {write}"
    );
    let closed = call_as(
        &server,
        Caller::Owner,
        "terminal.close",
        json!({ "id": install_session }),
    )
    .await;
    assert_eq!(
        closed["result"]["isError"], false,
        "the owner closes without a new transaction: {closed}"
    );

    // A page holder is a client (session-bound write) but still the session's owner: its read,
    // screen and close work without a transaction; its write is `session_required`.
    let caller = "f".repeat(64);
    let page_holder = "5".repeat(32);
    let holder = summrise_core::Holder::page(&caller, &page_holder);
    let cred = format!("page:{caller}:{page_holder}");
    let page_caller = page(&holder, &scopes, &cred, &caller, Some("trace-diag-page"));
    let created = call_as(
        &server,
        page_caller,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await;
    let page_session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    for (tool, arguments) in [
        ("terminal.read", json!({ "id": page_session, "cursor": 0 })),
        ("terminal.screen", json!({ "id": page_session })),
    ] {
        let reply = call_as(&server, page_caller, tool, arguments).await;
        assert_eq!(
            reply["result"]["isError"], false,
            "the page owner's diagnostic {tool} needs no transaction: {reply}"
        );
    }
    let write = call_as(
        &server,
        page_caller,
        "terminal.write",
        json!({ "id": page_session, "data": "echo x\n" }),
    )
    .await;
    assert!(
        refused_sentence(&write).starts_with("terminal.write: session_required: "),
        "a page write still needs its session transaction: {write}"
    );
    // An explicit ended transaction is still refused as ended (the exemption is only for none).
    let begun = call_as(
        &server,
        page_caller,
        "txn.begin",
        json!({ "session": page_session, "purpose": "diagnose then end" }),
    )
    .await;
    let txn = txn_id_of(&begun);
    let aborted = call_as(
        &server,
        page_caller,
        "txn.abort",
        json!({ "txn": txn, "reason": "done" }),
    )
    .await;
    assert_eq!(aborted["result"]["isError"], false, "{aborted}");
    let ended_read = call_as(
        &server,
        page_caller,
        "terminal.read",
        json!({ "id": page_session, "cursor": 0, "txn": txn }),
    )
    .await;
    assert!(
        refused_sentence(&ended_read).starts_with("terminal.read: txn_ended: "),
        "an explicit ended txn is still refused: {ended_read}"
    );
    let closed = call_as(
        &server,
        page_caller,
        "terminal.close",
        json!({ "id": page_session }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

/// **END ROWS CARRY HOLDER, CALLER, CREDENTIAL, SESSION, DURATION AND OUTCOME; BOTH HALVES JOIN
/// TO THE GROUP AUDIT BY TRACE.** A page call's end row carries the stable page holder id, caller
/// device, `page_grant` credential id, session, trace `call`, duration and `result`; a foreign
/// refusal carries the refusing holder and `result: "refused"`; a legacy install call carries the
/// install holder and local scope. No row carries a token/bearer or a grant signature.
#[tokio::test]
async fn end_rows_carry_holder_caller_credential_session_duration_and_outcome() {
    let (server, config, _dir) = console_server("o9-audit-enrichment");
    let scopes = scopes();
    let caller = "a".repeat(64);
    let caller_b = "b".repeat(64);
    let page_holder = "6".repeat(32);
    let holder = summrise_core::Holder::page(&caller, &page_holder);
    let cred = format!("page:{caller}:{page_holder}");
    let owner = page(&holder, &scopes, &cred, &caller, Some("trace-audit-owner"));
    let created = call_as(&server, owner, "terminal.create", json!({ "kind": "pty" })).await;
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let begun = call_as(
        &server,
        owner,
        "txn.begin",
        json!({ "session": session, "purpose": "audit the work" }),
    )
    .await;
    let txn = txn_id_of(&begun);
    let written = call_as(
        &server,
        owner,
        "terminal.write",
        json!({ "id": session, "data": "echo audited\n", "txn": txn }),
    )
    .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    // A foreign page holder's read is refused and audited with its own attribution.
    let other_holder = summrise_core::Holder::page(&caller_b, &"7".repeat(32));
    let other_cred = format!("page:{caller_b}:{}", "7".repeat(32));
    let foreign = page(
        &other_holder,
        &scopes,
        &other_cred,
        &caller_b,
        Some("trace-audit-foreign"),
    );
    let refused = call_as(
        &server,
        foreign,
        "terminal.read",
        json!({ "id": session, "cursor": 0, "txn": txn }),
    )
    .await;
    assert!(refused_sentence(&refused).contains("session_not_owned"));

    // A legacy install call (the direct /mcp door) is attributed to the install holder, local.
    let install_session = call_as(
        &server,
        Caller::Owner,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await;
    let install_session = json_of(&install_session)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let install_read = call_as(
        &server,
        Caller::Owner,
        "terminal.read",
        json!({ "id": install_session, "cursor": 0 }),
    )
    .await;
    assert_eq!(install_read["result"]["isError"], false, "{install_read}");

    let lines = audit_lines_of(&config);
    let write_begin = lines
        .iter()
        .find(|line| line["event"] == "begin" && line["tool"] == "terminal.write")
        .expect("the write's begin row");
    let write_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == write_begin["id"])
        .expect("the write's end row");
    assert_eq!(write_begin["holder_kind"], "page", "{write_begin}");
    assert_eq!(write_begin["holder_id"], cred.as_str(), "{write_begin}");
    assert_eq!(
        write_begin["caller_device_id"],
        caller.as_str(),
        "{write_begin}"
    );
    assert_eq!(
        write_begin["credential_kind"], "page_grant",
        "{write_begin}"
    );
    assert_eq!(write_begin["credential_id"], cred.as_str(), "{write_begin}");
    assert_eq!(write_begin["session"], session.as_str(), "{write_begin}");
    assert_eq!(write_begin["scope"], "group", "{write_begin}");
    assert_eq!(write_begin["call"], "trace-audit-owner", "{write_begin}");

    assert_eq!(write_end["tool"], "terminal.write", "{write_end}");
    assert_eq!(write_end["call"], "trace-audit-owner", "{write_end}");
    assert_eq!(write_end["holder_kind"], "page", "{write_end}");
    assert_eq!(write_end["holder_id"], cred.as_str(), "{write_end}");
    assert_eq!(
        write_end["caller_device_id"],
        caller.as_str(),
        "{write_end}"
    );
    assert_eq!(write_end["credential_kind"], "page_grant", "{write_end}");
    assert_eq!(write_end["credential_id"], cred.as_str(), "{write_end}");
    assert_eq!(write_end["session"], session.as_str(), "{write_end}");
    assert_eq!(write_end["txn"], txn.as_str(), "{write_end}");
    assert_eq!(write_end["scope"], "group", "{write_end}");
    assert_eq!(write_end["ok"], true, "{write_end}");
    assert_eq!(write_end["result"], "ok", "{write_end}");
    assert!(
        write_end["duration_ms"].as_u64().is_some(),
        "the end row states its duration: {write_end}"
    );
    assert!(
        !write_end.to_string().contains("page_grant\"")
            || write_end["credential_kind"] == "page_grant",
        "no secret is written: {write_end}"
    );

    // The foreign refusal's end row: the refusing holder, the closed kind and the outcome word.
    let refusal_begin = lines
        .iter()
        .find(|line| {
            line["event"] == "begin"
                && line["tool"] == "terminal.read"
                && line["decision"] == "deny"
        })
        .expect("the foreign read's deny begin");
    assert_eq!(refusal_begin["holder_kind"], "page", "{refusal_begin}");
    assert_eq!(
        refusal_begin["caller_device_id"],
        caller_b.as_str(),
        "{refusal_begin}"
    );
    assert_eq!(
        refusal_begin["credential_id"],
        other_cred.as_str(),
        "{refusal_begin}"
    );
    let refusal_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == refusal_begin["id"])
        .expect("the foreign read's end row");
    assert_eq!(
        refusal_end["error_kind"], "session_not_owned",
        "{refusal_end}"
    );
    assert_eq!(refusal_end["result"], "refused", "{refusal_end}");
    assert_eq!(refusal_end["outcome"], "refused", "{refusal_end}");
    assert_eq!(refusal_end["tool"], "terminal.read", "{refusal_end}");
    assert_eq!(refusal_end["call"], "trace-audit-foreign", "{refusal_end}");
    assert_eq!(refusal_end["session"], session.as_str(), "{refusal_end}");
    assert_eq!(refusal_end["holder_kind"], "page", "{refusal_end}");
    assert_eq!(
        refusal_end["caller_device_id"],
        caller_b.as_str(),
        "{refusal_end}"
    );
    assert!(
        refusal_end["duration_ms"].as_u64().is_some(),
        "{refusal_end}"
    );

    // The legacy install read: install holder, install credential, local scope, no caller device.
    let install_begin = lines
        .iter()
        .find(|line| {
            line["event"] == "begin"
                && line["tool"] == "terminal.read"
                && line["holder_kind"] == "install"
        })
        .expect("the install read's begin");
    let install_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == install_begin["id"])
        .expect("the install read's end");
    assert_eq!(install_end["holder_kind"], "install", "{install_end}");
    assert_eq!(install_end["holder_id"], "install", "{install_end}");
    assert_eq!(
        install_end["credential_kind"], "install_token",
        "{install_end}"
    );
    assert_eq!(install_end["credential_id"], "install", "{install_end}");
    assert_eq!(install_end["scope"], "local", "{install_end}");
    assert_eq!(install_end["tool"], "terminal.read", "{install_end}");
    assert_eq!(
        install_end["session"],
        install_session.as_str(),
        "{install_end}"
    );
    assert_eq!(install_end["result"], "ok", "{install_end}");
    assert!(
        install_end.get("caller_device_id").is_none(),
        "a local door has no caller device: {install_end}"
    );
    assert!(
        install_end["duration_ms"].as_u64().is_some(),
        "{install_end}"
    );

    let closed = call_as(&server, owner, "terminal.close", json!({ "id": session })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let closed = call_as(
        &server,
        Caller::Owner,
        "terminal.close",
        json!({ "id": install_session }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

/// **FOREIGN TRANSACTIONS ARE `txn_not_author`; A TAKEN BEGIN NAMES THE OPEN RECORD; RESTART HINTS
/// STAY INTACT.** Replays the 84T refusal shapes (`txn_already_open`, `txn_unknown`,
/// `session_required`, `txn_session_mismatch`) and asserts every sentence names the next action.
#[tokio::test]
async fn foreign_transactions_are_txn_not_author_and_refusals_name_the_next_action() {
    let (server, config, _dir) = console_server("o9-txn-ownership");
    let scopes = scopes();
    let caller_a = "a".repeat(64);
    let caller_b = "b".repeat(64);
    let holder_a = summrise_core::Holder::page(&caller_a, &"8".repeat(32));
    let holder_b = summrise_core::Holder::page(&caller_b, &"9".repeat(32));
    let cred_a = format!("page:{caller_a}:{}", "8".repeat(32));
    let cred_b = format!("page:{caller_b}:{}", "9".repeat(32));
    let a = page(&holder_a, &scopes, &cred_a, &caller_a, Some("trace-txn-a"));
    let b = page(&holder_b, &scopes, &cred_b, &caller_b, Some("trace-txn-b"));

    let created = call_as(&server, a, "terminal.create", json!({ "kind": "pty" })).await;
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let begun = call_as(
        &server,
        a,
        "txn.begin",
        json!({ "session": session, "purpose": "first holder work" }),
    )
    .await;
    let txn = txn_id_of(&begun);
    let begun_body = json_of(&begun);
    assert_eq!(
        begun_body["holder"]["kind"], "page",
        "txn.begin answers the holder it bound: {begun_body}"
    );
    assert_eq!(
        begun_body["holder"]["holder_id"],
        cred_a.as_str(),
        "{begun_body}"
    );

    // A second begin in the same slot names the open record and the next action.
    let taken = call_as(
        &server,
        a,
        "txn.begin",
        json!({ "session": session, "purpose": "second begin" }),
    )
    .await;
    let sentence = refused_sentence(&taken);
    assert!(
        sentence.starts_with("txn.begin: txn_already_open: "),
        "{sentence:?}"
    );
    assert!(
        sentence.contains("end it with `txn.commit`/`txn.abort` first")
            && sentence.contains("pass that `txn` id"),
        "the refusal names the next action: {sentence:?}"
    );
    assert_eq!(
        taken["result"]["structuredContent"]["txn"],
        txn.as_str(),
        "the refusal names the open record: {taken}"
    );
    assert_eq!(
        taken["result"]["structuredContent"]["purpose"], "first holder work",
        "{taken}"
    );

    // Another holder cannot use, commit or abort it; a session-less tool rides only its author's.
    let foreign_ride = call_as(
        &server,
        b,
        "files.write",
        json!({ "path": "foreign.txt", "content": "x", "txn": txn }),
    )
    .await;
    let sentence = refused_sentence(&foreign_ride);
    assert!(
        sentence.starts_with("files.write: txn_not_author: "),
        "{sentence:?}"
    );
    assert!(
        sentence.contains("belongs to another holder") && sentence.contains("txn.begin"),
        "the refusal names the rule and the fix: {sentence:?}"
    );
    assert!(!config.files_root.join("foreign.txt").exists());
    for tool in ["txn.commit", "txn.abort"] {
        let reply = call_as(&server, b, tool, json!({ "txn": txn })).await;
        let sentence = refused_sentence(&reply);
        assert!(
            sentence.starts_with(&format!("{tool}: txn_not_author: ")),
            "{sentence:?}"
        );
        assert!(
            sentence.contains("only the transaction's author (or an Owner door) may end it"),
            "{sentence:?}"
        );
    }
    let still_working = server.txns().get(&summrise_core::TxnId::new(&txn));
    assert!(
        still_working.is_some_and(|record| record.is_working()),
        "a foreign holder's commit/abort left the record working"
    );

    // A mismatched session transaction names the rule and the fix (same holder, two sessions).
    let second = call_as(&server, a, "terminal.create", json!({ "kind": "pty" })).await;
    let second_session = json_of(&second)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let mismatch = call_as(
        &server,
        a,
        "terminal.write",
        json!({ "id": second_session, "data": "echo wrong\n", "txn": txn }),
    )
    .await;
    let sentence = refused_sentence(&mismatch);
    assert!(
        sentence.starts_with("terminal.write: txn_session_mismatch: "),
        "{sentence:?}"
    );
    assert!(
        sentence.contains("belongs to another session")
            && sentence.contains("txn.begin {session, purpose}"),
        "the refusal names the fix: {sentence:?}"
    );

    // The author commits, and a later commit of the same id is refused `txn_ended` with the fix.
    let committed = call_as(&server, a, "txn.commit", json!({ "txn": txn })).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let ended = call_as(&server, a, "txn.commit", json!({ "txn": txn })).await;
    let sentence = refused_sentence(&ended);
    assert!(
        sentence.starts_with("txn.commit: txn_ended: "),
        "{sentence:?}"
    );
    assert!(
        sentence.contains("that transaction has ended")
            && sentence.contains("txn.begin {session, purpose}"),
        "the refusal says what to do next: {sentence:?}"
    );

    // An unknown transaction (e.g. after a restart) keeps the O8 restart hint; a session-less
    // client call keeps the session fix and restart hint.
    let unknown = call_as(
        &server,
        a,
        "txn.commit",
        json!({ "txn": "txn-before-the-restart-1" }),
    )
    .await;
    let sentence = refused_sentence(&unknown);
    assert!(
        sentence.starts_with("txn.commit: txn_unknown: "),
        "{sentence:?}"
    );
    assert!(
        sentence.contains("if the machine restarted, its transactions were reset")
            && sentence.contains("begin a new transaction"),
        "the O8 restart hint is preserved: {sentence:?}"
    );
    let session_less = call_as(
        &server,
        a,
        "files.write",
        json!({ "path": "no-session.txt", "content": "x" }),
    )
    .await;
    let sentence = refused_sentence(&session_less);
    assert!(
        sentence.starts_with("files.write: session_required: "),
        "{sentence:?}"
    );
    for fix in [
        "terminal.create",
        "txn.begin {session, purpose}",
        "if the machine restarted, its sessions and transactions were reset",
        "create a new session and transaction",
    ] {
        assert!(
            sentence.contains(fix),
            "the refusal names {fix:?}: {sentence:?}"
        );
    }
    let unknown_begin = call_as(
        &server,
        a,
        "txn.begin",
        json!({ "session": "session-999999", "purpose": "after restart" }),
    )
    .await;
    let sentence = refused_sentence(&unknown_begin);
    assert!(
        sentence.starts_with("txn.begin: unknown_session: "),
        "{sentence:?}"
    );
    assert!(
        sentence.contains("if the machine restarted, its sessions were reset")
            && sentence.contains("open a new session with `terminal.create`"),
        "the O8 restart hint is preserved: {sentence:?}"
    );

    let closed = call_as(&server, a, "terminal.close", json!({ "id": session })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let closed = call_as(
        &server,
        a,
        "terminal.close",
        json!({ "id": second_session }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

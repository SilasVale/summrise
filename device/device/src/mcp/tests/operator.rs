//! Operator control through the real gates and routes: approval policy/pending/decisions,
//! presence (active `/events` connections), pause/resume, cancel, takeover/handback/end and the
//! local-page security boundary. These are the final-contract tests (D11), not the legacy
//! `-32002` approval flow.

// Tests that drive a POSIX shell fixture (`/bin/sh`, `/bin/cat`) are `#[cfg(unix)]`: Windows has no
// such paths, and the gates they model (pause/takeover/handback/end, cancel, hard failure) are run
// by the Linux CI job and the documented clean-tree gate. The platform-neutral operator tests stay
// unconditional.
use super::super::*;
use super::fixture::*;
use super::helpers::*;

use crate::capabilities::terminal::SessionId;
use crate::operator::approval::{ApprovalState, Decision};
use crate::operator::policy::PolicyUpdate;
use crate::remote::{CallControl, CancelReason};
use summrise_core::{TaskId, TaskState};

fn now_ms() -> i64 {
    crate::http::now_ms()
}

async fn raw_tool(
    server: &DeviceServer,
    id: u64,
    name: &str,
    arguments: Value,
    meta: Option<Value>,
    caller: Caller<'_>,
) -> Value {
    let mut params = json!({ "name": name, "arguments": arguments });
    if let Some(meta) = meta {
        params["_meta"] = json!({ "summrise": meta });
    }
    server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": params
            }),
            caller,
        )
        .await
}

fn code_of(reply: &Value) -> &str {
    reply["result"]["structuredContent"]["code"]
        .as_str()
        .unwrap_or("")
}

async fn wait_pending(server: &DeviceServer, at_least: usize) {
    for _ in 0..400 {
        if server.operator().approvals.pending_count() >= at_least {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "no pending approval appeared (count {})",
        server.operator().approvals.pending_count()
    );
}

async fn wait_audit_event(config: &crate::config::Config, event: &str, count: usize) -> Vec<Value> {
    for _ in 0..400 {
        let lines = audit_lines_of(config);
        let found: Vec<Value> = lines
            .iter()
            .filter(|line| line["event"] == event)
            .cloned()
            .collect();
        if found.len() >= count {
            return found;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let lines = audit_lines_of(config);
    panic!("expected {count} `{event}` audit rows; have {lines:?}");
}

fn relax_policy(server: &DeviceServer) {
    let planned = server
        .operator()
        .policy
        .plan_update(&PolicyUpdate {
            client_key: None,
            ask_tools: Some(Vec::new()),
            browser_actions: None,
            expected_revision: Some(1),
        })
        .expect("the default policy can be narrowed in a test");
    server
        .operator()
        .policy
        .commit(planned, now_ms())
        .expect("commit");
}

/// The runtime automates routine calls by default; this test exercises the approval mechanism,
/// so it explicitly configures the two tools it asks the page about.
fn ask_for_runs_and_file_writes(server: &DeviceServer) {
    let planned = server
        .operator()
        .policy
        .plan_update(&PolicyUpdate {
            client_key: None,
            ask_tools: Some(vec!["runs.exec".to_owned(), "files.write".to_owned()]),
            browser_actions: None,
            expected_revision: Some(1),
        })
        .expect("configured approval policy is valid");
    server
        .operator()
        .policy
        .commit(planned, now_ms())
        .expect("commit");
}

// ── Server-level approval gate ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn approval_gate_allows_once_denies_expires_cancels_and_never_leaks_arguments() {
    let (server, config, _dir) = approval_server("op-approval-flow");
    ask_for_runs_and_file_writes(&server);
    let audit = server.audit.clone();
    let guard = server.operator().enter_page_viewer(audit.clone(), None);
    assert!(server.operator().presence.is_present());

    // 1. Configured ask policy: `runs.exec` asks. A page-connected allow_once runs the exact call once.
    let server2 = server.clone();
    let call = tokio::spawn(async move {
        raw_tool(
            &server2,
            1,
            "runs.exec",
            json!({ "command": "echo", "args": ["approved-hi"] }),
            None,
            Caller::Owner,
        )
        .await
    });
    wait_pending(&server, 1).await;
    let pending = server.operator().approvals.list(None)["pending"][0].clone();
    let approval_id = pending["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    assert_eq!(pending["tool"], "runs.exec");
    assert_eq!(pending["state"], "pending");
    assert!(
        pending.get("txn").is_none(),
        "pending carries no txn: {pending}"
    );
    assert_eq!(
        server.operator().calls.list()[0].approval_id.as_deref(),
        Some(approval_id.as_str()),
        "the in-flight entry names its pending approval"
    );
    let claimed = server
        .operator()
        .approvals
        .claim_decision(&approval_id, Decision::AllowOnce, now_ms())
        .expect("decision accepted");
    let finished = server
        .operator()
        .approvals
        .finish_decision(&claimed, now_ms())
        .expect("decision committed");
    assert_eq!(finished.state, ApprovalState::AllowedOnce);
    let reply = call.await.expect("call task joined");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(
        text_of(&reply).contains("approved-hi"),
        "the approved runs.exec ran: {reply}"
    );
    let requested = wait_audit_event(&config, "approval.requested", 1).await;
    assert_eq!(requested[0]["approval_id"], approval_id);
    assert!(requested[0].get("txn").is_none());
    assert!(
        requested[0].get("arguments").is_none(),
        "requested rows carry summaries only: {}",
        requested[0]
    );

    // 2. Deny: a structured `approval_denied` and no side effect; arguments never reach the page
    //    or the audit rows (only the scrubbed summary).
    let server2 = server.clone();
    let sentinel = "SENTINEL_APPROVAL_SECRET";
    let call = tokio::spawn(async move {
        raw_tool(
            &server2,
            2,
            "files.write",
            json!({ "path": "denied.txt", "content": sentinel }),
            None,
            Caller::Owner,
        )
        .await
    });
    wait_pending(&server, 1).await;
    let pending = server.operator().approvals.list(None)["pending"][0].clone();
    assert_eq!(pending["tool"], "files.write");
    assert!(
        !pending.to_string().contains(sentinel),
        "pending objects carry no argument payloads: {pending}"
    );
    let approval_id = pending["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    let claimed = server
        .operator()
        .approvals
        .claim_decision(&approval_id, Decision::Deny, now_ms())
        .expect("decision accepted");
    server
        .operator()
        .approvals
        .finish_decision(&claimed, now_ms())
        .expect("denied");
    let reply = call.await.expect("call task joined");
    assert_eq!(code_of(&reply), "approval_denied", "{reply}");
    assert!(
        !config.files_root.join("denied.txt").exists(),
        "deny ran nothing"
    );
    let requested = wait_audit_event(&config, "approval.requested", 2).await;
    assert_eq!(requested[1]["tool"], "files.write");
    assert!(requested[1].get("txn").is_none());
    let audit_text = fs::read_to_string(config.data.join("events.jsonl")).expect("audit readable");
    assert!(
        !audit_text.contains(sentinel),
        "audit rows never carry argument payloads"
    );

    // 3. Deadline: the approval TTL is min(60 s, deadline - 250 ms); no decision → expired, no run.
    let server2 = server.clone();
    let deadline = (now_ms() + 1_400) as u64;
    let call = tokio::spawn(async move {
        raw_tool_controlled(
            &server2,
            3,
            "files.write",
            json!({ "path": "expired.txt", "content": "x" }),
            CallControl::new(deadline),
        )
        .await
    });
    wait_pending(&server, 1).await;
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the approval expired at its TTL")
        .expect("call task joined");
    assert_eq!(code_of(&reply), "approval_expired", "{reply}");
    assert!(!config.files_root.join("expired.txt").exists());
    assert_eq!(server.operator().approvals.pending_count(), 0);
    let decided = wait_audit_event(&config, "approval.decided", 1).await;
    assert_eq!(decided[0]["decision"], "expired");
    assert_eq!(decided[0]["state"], "expired");
    assert!(
        decided[0].get("txn").is_none(),
        "operator rows carry no txn: {}",
        decided[0]
    );

    // 4. Caller disconnect: cancel the in-flight trace → `approval_cancelled`,
    //    reason `caller_disconnected`, nothing runs.
    let server2 = server.clone();
    let call = tokio::spawn(async move {
        raw_tool(
            &server2,
            4,
            "files.write",
            json!({ "path": "disconnect.txt", "content": "x" }),
            None,
            Caller::Owner,
        )
        .await
    });
    wait_pending(&server, 1).await;
    let pending = server.operator().approvals.list(None)["pending"][0].clone();
    let trace = pending["call"].as_str().expect("call trace").to_owned();
    let cancelled = server
        .operator()
        .calls
        .cancel_trace(&trace, CancelReason::CallerDisconnected)
        .expect("the in-flight call is cancellable");
    assert_eq!(cancelled.trace, trace);
    let reply = call.await.expect("call task joined");
    assert_eq!(code_of(&reply), "approval_cancelled", "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["cause"],
        "caller_disconnected"
    );
    assert!(!config.files_root.join("disconnect.txt").exists());
    let decided = wait_audit_event(&config, "approval.decided", 2).await;
    assert_eq!(decided[1]["state"], "cancelled");
    assert_eq!(decided[1]["reason"], "caller_disconnected");

    // 5. Last page viewer closes: pending cancels `page_closed`; a new ask with no page is
    //    `approval_unavailable` immediately (no pending, no side effect).
    let server2 = server.clone();
    let call = tokio::spawn(async move {
        raw_tool(
            &server2,
            5,
            "files.write",
            json!({ "path": "pageclosed.txt", "content": "x" }),
            None,
            Caller::Owner,
        )
        .await
    });
    wait_pending(&server, 1).await;
    // The pending is inserted before the call audits `approval.requested` and re-checks presence.
    // Wait for that request row, then give the call task a turn to pass the post-insert re-check
    // and park on the pending: closing the page earlier takes the documented early-close
    // `approval_unavailable`/`page_absent` refusal instead of the `page_closed` cancellation.
    wait_audit_event(&config, "approval.requested", 5).await;
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    drop(guard);
    let reply = call.await.expect("call task joined");
    assert_eq!(code_of(&reply), "approval_cancelled", "{reply}");
    assert_eq!(reply["result"]["structuredContent"]["cause"], "page_closed");
    assert!(!config.files_root.join("pageclosed.txt").exists());
    let decided = wait_audit_event(&config, "approval.decided", 3).await;
    assert_eq!(decided[2]["reason"], "page_closed");
    assert!(!server.operator().presence.is_present());

    let reply = raw_tool(
        &server,
        6,
        "files.write",
        json!({ "path": "nopage.txt", "content": "x" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(code_of(&reply), "approval_unavailable", "{reply}");
    assert_eq!(reply["result"]["structuredContent"]["cause"], "page_absent");
    assert_eq!(
        server.operator().approvals.pending_count(),
        0,
        "no pending created"
    );
    assert!(!config.files_root.join("nopage.txt").exists());

    // 7. Read-only calls never ask, even with no page connected.
    let reply = raw_tool(
        &server,
        7,
        "files.list",
        json!({ "path": "." }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
}

/// `tools/call` with an explicit cancellation control (deadline).
async fn raw_tool_controlled(
    server: &DeviceServer,
    id: u64,
    name: &str,
    arguments: Value,
    control: CallControl,
) -> Value {
    server
        .handle_controlled(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
            Caller::Owner,
            Some(control),
        )
        .await
}

// ── Pause / takeover / handback / end matrix + F3 fixes ─────────────────────────────────────

#[cfg(unix)]
#[tokio::test]
async fn pause_takeover_handback_end_matrix_with_real_sessions_and_legacy_txn() {
    let (server, config, _dir) = approval_server("op-takeover-matrix");
    relax_policy(&server);
    let begun = raw_tool(
        &server,
        1,
        "task.begin",
        json!({ "title": "Takeover matrix" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let task_key = TaskId::parse(&task_id).expect("a well-formed task id");
    let created = raw_tool(
        &server,
        2,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("session id")
        .to_owned();
    let session_key = SessionId::parse(&session).expect("a well-formed session id");
    assert!(
        server
            .txns
            .task(&task_key)
            .expect("task")
            .sessions
            .contains_key(&session),
        "terminal.create attached the session to the task"
    );
    let ai_write = raw_tool(
        &server,
        3,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-before\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(ai_write["result"]["isError"], false, "{ai_write}");

    // A legacy session transaction the AI began on the task-owned session (F3b).
    let legacy_txn = server
        .txns
        .begin(
            Holder::install(),
            "legacy session txn on a task session",
            Some(SessionRef::new(session.as_str())),
            None,
            now_ms(),
        )
        .expect("the legacy session txn opens")
        .id()
        .clone();
    assert!(server
        .txns
        .working_on(&SessionRef::new(session.as_str()))
        .is_some());

    // Takeover: pauses, cancels/drains, transfers the session holder to `panel` and hands the
    // task over; the active legacy txn must not block the operator (F3b).
    let takeover = server
        .operator_takeover(&task_id, None)
        .await
        .expect("takeover");
    assert_eq!(takeover["state"], "handed_over");
    assert_eq!(
        server.txns.task(&task_key).expect("task").state,
        TaskState::HandedOver
    );
    assert_eq!(
        server.terminal.holder_of(&session_key),
        Some(Holder::panel())
    );
    let panel_write = raw_tool(
        &server,
        4,
        "terminal.write",
        json!({ "id": session, "data": "echo panel-after-takeover\n" }),
        None,
        Caller::Panel,
    )
    .await;
    assert_eq!(
        panel_write["result"]["isError"], false,
        "the handed-over effective holder operates the session despite the AI's legacy txn: {panel_write}"
    );
    // `legacy_txn` is still working (the task's own working txn is separate); close it so the
    // handback path is not accidentally riding a legacy id.
    let legacy = server.txns.get(&legacy_txn).expect("legacy txn");
    assert_eq!(
        legacy.task(),
        None,
        "a txn.begin {session} on a task session stays a legacy txn"
    );

    // The former AI owner cannot reclaim the handed-over task or its session.
    let reclaimed = raw_tool(
        &server,
        5,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-clawback\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(code_of(&reclaimed), "task_handed_over", "{reclaimed}");
    let reclaimed_end = raw_tool(
        &server,
        6,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        code_of(&reclaimed_end),
        "task_handed_over",
        "{reclaimed_end}"
    );

    // Handback: the session goes back to the AI holder and the task resumes.
    let handback = server
        .operator_handback(&task_id, Some(std::slice::from_ref(&session)))
        .await
        .expect("handback");
    assert_eq!(handback["state"], "running");
    assert_eq!(
        server.terminal.holder_of(&session_key),
        Some(Holder::install())
    );
    let resumed = raw_tool(
        &server,
        7,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-resumed\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        resumed["result"]["isError"], false,
        "AI resumes after handback: {resumed}"
    );

    // Pause the task: the AI is refused `task_paused` before any session/PTY side effect; the
    // operator's page may keep operating and creating sessions under the paused task (F3a).
    let pause = server
        .operator_pause("task", Some(&task_id), true, Some("operator pause"))
        .await
        .expect("pause");
    assert_eq!(pause["paused"], true);
    let ai_paused_write = raw_tool(
        &server,
        8,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-paused\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        code_of(&ai_paused_write),
        "task_paused",
        "{ai_paused_write}"
    );
    let before_sessions = server.txns.task(&task_key).expect("task").sessions.len();
    let ai_paused_create = raw_tool(
        &server,
        9,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        Some(json!({ "task": task_id })),
        Caller::Owner,
    )
    .await;
    assert_eq!(
        code_of(&ai_paused_create),
        "task_paused",
        "{ai_paused_create}"
    );
    assert_eq!(
        server.txns.task(&task_key).expect("task").sessions.len(),
        before_sessions,
        "a refused create opens no session"
    );
    let panel_paused_write = raw_tool(
        &server,
        10,
        "terminal.write",
        json!({ "id": session, "data": "echo panel-while-paused\n" }),
        None,
        Caller::Panel,
    )
    .await;
    assert_eq!(
        panel_paused_write["result"]["isError"], false,
        "{panel_paused_write}"
    );
    let panel_create = raw_tool(
        &server,
        11,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        Some(json!({ "task": task_id })),
        Caller::Panel,
    )
    .await;
    assert_eq!(
        panel_create["result"]["isError"], false,
        "operator attach on paused task: {panel_create}"
    );
    assert_eq!(
        server.txns.task(&task_key).expect("task").sessions.len(),
        before_sessions + 1
    );

    // End: effective-holder operator ends the paused task; terminals stay live with the operator.
    let end = server
        .operator_end(&task_id, "aborted", Some("done by the operator"))
        .await
        .expect("end");
    assert_eq!(end["state"], "aborted");
    let ended = server.txns.task(&task_key).expect("retained task");
    assert!(ended.state.is_ended());
    assert_eq!(
        ended.ended_by.as_ref().map(Holder::identity),
        Some("panel".to_owned())
    );
    assert_eq!(ended.reason.as_deref(), Some("done by the operator"));
    assert_eq!(
        server.terminal.holder_of(&session_key),
        Some(Holder::panel())
    );
    let ai_after_end = raw_tool(
        &server,
        12,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-ended\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(ai_after_end["result"]["isError"], true, "{ai_after_end}");
    assert!(
        matches!(
            code_of(&ai_after_end),
            "task_ended" | "session_not_owned" | "task_not_owned"
        ),
        "AI is refused after the operator ended the task: {ai_after_end}"
    );

    // Audit trail: every operator transition is an audited row; operator rows carry no `txn`.
    let lines = audit_lines_of(&config);
    for event in [
        "handover.started",
        "handover",
        "task.handed_over",
        "task.handback",
        "operator.paused",
        "task.ended_by_operator",
    ] {
        assert!(
            lines.iter().any(|line| line["event"] == event),
            "missing `{event}` audit row"
        );
    }
    let ended_row = lines
        .iter()
        .find(|line| line["event"] == "task.ended_by_operator")
        .expect("the end audit row");
    assert_eq!(ended_row["outcome"], "aborted");
    assert_eq!(ended_row["reason"], "done by the operator");
    assert_eq!(ended_row["task_id"], task_id);
    for line in &lines {
        if line["by"] == "operator" {
            assert!(
                line.get("txn").is_none(),
                "operator row carries no txn: {line}"
            );
            assert!(
                line.get("arguments").is_none(),
                "operator row carries no arguments: {line}"
            );
        }
    }
}

// ── Local HTTP routes, security boundary, SSE presence and approval decision ────────────────

fn device_base(device: &Device) -> String {
    device.mcp_url.trim_end_matches("/mcp").to_owned()
}

/// The fixture boots the router with `config.port = 0` (an ephemeral listener), and the local
/// origin gate compares `Origin` against the configured port; the exact-origin form is
/// therefore `http://127.0.0.1:0` here. The foreign-origin and missing-metadata refusals use the
/// same gate. (Production config carries the real port.)
fn device_origin(_device: &Device) -> String {
    "http://127.0.0.1:0".to_owned()
}

async fn http_get(url: &str) -> (u16, Value) {
    let response = reqwest::Client::new()
        .get(url)
        .send()
        .await
        .expect("GET answers");
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    let value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, value)
}

async fn http_post(url: &str, headers: &[(&str, &str)], body: &str) -> (u16, Value) {
    let mut request = reqwest::Client::new()
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_owned());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send().await.expect("POST answers");
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    let value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, value)
}

fn post_body(value: Value) -> String {
    value.to_string()
}

/// Wait until `GET /api/local/operator` reports the requested `page_present` value.
async fn wait_page_present(base: &str, present: bool) {
    for _ in 0..300 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["page_present"] == json!(present) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("page_present never became {present}");
}

/// Wait until `GET /api/local/operator` reports exactly `viewers` open `/events` connections.
async fn wait_page_viewers(base: &str, viewers: u64) {
    for _ in 0..300 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["page_viewers"] == json!(viewers) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("page_viewers never became {viewers}");
}

/// Wait until at least `count` pending approvals are listed on `GET /api/local/approvals`.
async fn wait_http_pending(base: &str, count: usize) {
    for _ in 0..400 {
        let (status, list) = http_get(&format!("{base}/api/local/approvals")).await;
        assert_eq!(status, 200, "{list}");
        if list["pending"]
            .as_array()
            .is_some_and(|pending| pending.len() >= count)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("expected {count} pending approvals");
}

/// Wait until at least `count` calls are listed in `GET /api/local/operator` `in_flight`.
async fn wait_http_in_flight(base: &str, count: usize) {
    for _ in 0..400 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.len() >= count)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("expected {count} in-flight calls");
}

/// Wait until `GET /api/local/operator` lists an in-flight call for `tool`.
async fn wait_http_in_flight_tool(base: &str, tool: &str) {
    for _ in 0..400 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.iter().any(|call| call["tool"] == tool))
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no in-flight call with tool `{tool}` appeared");
}

fn count_audit_event(config: &crate::config::Config, event: &str) -> usize {
    audit_lines_of(config)
        .iter()
        .filter(|line| line["event"] == event)
        .count()
}

async fn post_stop(base: &str, origin: &str) -> (u16, Value) {
    // The CLI (`scripts/operator-stop`) posts a JSON object (`{}` or `{"reason":...}`).
    http_post(
        &format!("{base}/api/local/operator/stop"),
        &[("origin", origin)],
        "{}",
    )
    .await
}

#[tokio::test]
async fn http_operator_routes_guard_security_policy_pause_sse_presence_and_decision() {
    let device = start("op-http-routes").await;
    let base = device_base(&device);
    let origin = device_origin(&device);

    // 1. The policy read answers the fixture's relaxed policy; no presence yet.
    let (status, policy) = http_get(&format!("{base}/api/local/approvals/policy")).await;
    assert_eq!(status, 200, "{policy}");
    assert_eq!(policy["revision"], 1);
    assert_eq!(policy["page_present"], false);
    assert_eq!(policy["limits"]["max_pending"], 32);

    // 2. State-changing routes require the exact local Origin: missing/cross-site/foreign fail.
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[],
        &post_body(json!({ "scope": "all", "paused": true })),
    )
    .await;
    assert_eq!(status, 403, "no Origin/Sec-Fetch-Site refused: {refused}");
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", "http://evil.example")],
        &post_body(json!({ "scope": "all", "paused": true })),
    )
    .await;
    assert_eq!(status, 403, "foreign Origin refused: {refused}");
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("sec-fetch-site", "cross-site")],
        &post_body(json!({ "scope": "all", "paused": true })),
    )
    .await;
    assert_eq!(status, 403, "cross-site fetch metadata refused: {refused}");
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        "not json",
    )
    .await;
    assert_eq!(status, 400, "malformed body refused: {refused}");
    let oversize = format!(
        "{{\"scope\":\"all\",\"paused\":true,\"reason\":\"{}\"}}",
        "x".repeat(9_000)
    );
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        &oversize,
    )
    .await;
    assert_eq!(status, 413, "oversize body refused: {refused}");

    // 3. Policy update: CAS revision, closed validation, audit row; no policy change on refusal.
    let (status, updated) = http_post(
        &format!("{base}/api/local/approvals/policy"),
        &[("origin", origin.as_str())],
        &post_body(json!({
            "ask_tools": ["terminal.write","runs.exec","files.write","files.mkdir","host.restart"],
            "expected_revision": 1
        })),
    )
    .await;
    assert_eq!(status, 200, "policy update accepted: {updated}");
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["default"]["ask_tools"][0], "files.mkdir");
    let (status, conflict) = http_post(
        &format!("{base}/api/local/approvals/policy"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "ask_tools": [], "expected_revision": 1 })),
    )
    .await;
    assert_eq!(status, 409, "stale revision conflicts: {conflict}");
    assert_eq!(conflict["error"]["code"], "policy_conflict");
    assert_eq!(conflict["revision"], 2);
    let (status, invalid) = http_post(
        &format!("{base}/api/local/approvals/policy"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "ask_tools": ["files.list"], "expected_revision": 2 })),
    )
    .await;
    assert_eq!(status, 400, "read-only tools never ask: {invalid}");
    assert_eq!(invalid["error"]["code"], "invalid_policy");
    let (status, invalid) = http_post(
        &format!("{base}/api/local/approvals/policy"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "ask_tools": ["no.such.tool"], "expected_revision": 2 })),
    )
    .await;
    assert_eq!(status, 400, "unknown tools refused: {invalid}");
    let (status, unchanged) = http_get(&format!("{base}/api/local/approvals/policy")).await;
    assert_eq!(status, 200);
    assert_eq!(
        unchanged["revision"], 2,
        "refused updates never change the file"
    );
    let policy_rows = wait_audit_event(&device.config, "approval.policy.updated", 1).await;
    assert_eq!(policy_rows[0]["revision"], 2);

    // 4. Operator snapshot + pause all: AI calls are refused `operator_paused`, page calls are
    //    exempt; only the operator resumes.
    let (status, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
    assert_eq!(status, 200, "{snapshot}");
    assert_eq!(snapshot["operator_paused"], false);
    assert_eq!(snapshot["page_present"], false);
    let (status, paused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "scope": "all", "paused": true, "reason": "test pause" })),
    )
    .await;
    assert_eq!(status, 200, "{paused}");
    assert_eq!(paused["operator_paused"], true);
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let paused_call = client.call_raw("files.list", json!({ "path": "." })).await;
    assert_eq!(code_of(&paused_call), "operator_paused", "{paused_call}");
    let panel_state = panel_call(&base, &origin, "state.get", json!({})).await;
    assert_eq!(
        panel_state["result"]["isError"], false,
        "page calls are exempt from pause: {panel_state}"
    );
    let (status, resumed) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "scope": "all", "paused": false })),
    )
    .await;
    assert_eq!(status, 200, "{resumed}");
    assert_eq!(resumed["operator_paused"], false);
    let resumed_call = client.call_raw("files.list", json!({ "path": "." })).await;
    assert_eq!(resumed_call["result"]["isError"], false, "{resumed_call}");
    assert_eq!(
        wait_audit_event(&device.config, "operator.paused", 1)
            .await
            .len(),
        1
    );
    assert_eq!(
        wait_audit_event(&device.config, "operator.resumed", 1)
            .await
            .len(),
        1
    );

    // 5. `/events` is the presence channel: one live SSE connection makes the page present;
    //    dropping it clears presence. No `/api/local/presence` route exists.
    let sse = reqwest::Client::new()
        .get(format!("{base}/events"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("the events stream opens");
    let mut present = false;
    for _ in 0..200 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["page_present"] == true {
            present = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(present, "an active /events SSE connection is page presence");
    let (status, absent) = http_get(&format!("{base}/api/local/presence")).await;
    assert_eq!(
        status, 404,
        "the legacy presence heartbeat route is gone: {absent}"
    );

    // 6. Approval decision round trip on the live page: `files.write` asks; the page sees the
    //    pending; `allow_once` runs the exact call once; the file appears; no argument payload
    //    reaches the page or the audit rows.
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let sentinel = "HTTP_SENTINEL_CONTENT";
    let call = tokio::spawn(async move {
        client
            .call_raw(
                "files.write",
                json!({ "path": "http-allow.txt", "content": sentinel }),
            )
            .await
    });
    let mut approval_id = None;
    for _ in 0..400 {
        let (status, list) = http_get(&format!("{base}/api/local/approvals")).await;
        assert_eq!(status, 200, "{list}");
        if let Some(pending) = list["pending"]
            .as_array()
            .and_then(|pending| pending.first())
        {
            approval_id = pending["approval_id"].as_str().map(str::to_owned);
            assert_eq!(pending["tool"], "files.write");
            assert!(!pending.to_string().contains(sentinel));
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let approval_id = approval_id.expect("a pending approval reached the page");
    // Strict decision body: only `{decision}`; no argument replay, no unknown fields.
    let (status, refused) = http_post(
        &format!("{base}/api/local/approvals/{approval_id}/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "allow_once", "arguments": {} })),
    )
    .await;
    assert_eq!(status, 400, "a decision carries no arguments: {refused}");
    let (status, refused) = http_post(
        &format!("{base}/api/local/approvals/{approval_id}/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "always" })),
    )
    .await;
    assert_eq!(status, 400, "only allow_once|deny exist: {refused}");
    let (status, decided) = http_post(
        &format!("{base}/api/local/approvals/{approval_id}/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "allow_once" })),
    )
    .await;
    assert_eq!(status, 200, "decision accepted: {decided}");
    assert_eq!(decided["state"], "allowed_once");
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the approved call finished")
        .expect("call task joined");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        fs::read_to_string(device.config.files_root.join("http-allow.txt"))
            .expect("the file exists"),
        sentinel
    );
    // Replaying the same decision is a late decision on a terminal approval: 409, no second run.
    let (status, late) = http_post(
        &format!("{base}/api/local/approvals/{approval_id}/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "allow_once" })),
    )
    .await;
    assert_eq!(
        status, 409,
        "a consumed approval cannot be replayed: {late}"
    );
    assert!(
        matches!(
            late["error"]["code"].as_str(),
            Some("approval_not_pending" | "approval_expired" | "approval_cancelled")
        ),
        "{late}"
    );
    let (status, unknown) = http_post(
        &format!("{base}/api/local/approvals/apr_00000000000000000000000000000000/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "deny" })),
    )
    .await;
    assert_eq!(status, 404, "{unknown}");
    assert_eq!(unknown["error"]["code"], "approval_unknown");
    // The page's own copy of the decision: approval_id is page-only, and the audit/event rows
    // never carry the content or a txn.
    let audit_text = fs::read_to_string(device.config.data.join("events.jsonl")).expect("audit");
    assert!(
        !audit_text.contains(sentinel),
        "audit rows carry no argument payloads"
    );
    let decided_rows = wait_audit_event(&device.config, "approval.decided", 1).await;
    assert_eq!(decided_rows[0]["decision"], "allow_once");
    assert!(decided_rows[0].get("txn").is_none());

    // 7. Closing the last `/events` connection cancels a pending approval as `page_closed`.
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let call = tokio::spawn(async move {
        client
            .call_raw(
                "files.write",
                json!({ "path": "closed-page.txt", "content": "x" }),
            )
            .await
    });
    let mut pending_ready = false;
    for _ in 0..400 {
        let (_, list) = http_get(&format!("{base}/api/local/approvals")).await;
        if list["pending"]
            .as_array()
            .is_some_and(|pending| !pending.is_empty())
        {
            pending_ready = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        pending_ready,
        "a pending approval reached the page before close"
    );
    // The pending reaches the page before the call has audited `approval.requested` (which is
    // emitted immediately before the post-insert presence re-check). Wait for that request row,
    // then give the call task a turn to pass the re-check and park on the pending before closing
    // `/events`: closing while the call is still inside `events::emit` takes the documented
    // early-close `approval_unavailable`/`page_absent` refusal ("the local page closed before it
    // could decide this call; nothing ran") instead of the pending `page_closed` cancellation
    // this step pins. Both refuse with no side effect and audit the cancellation.
    let requested = wait_audit_event(&device.config, "approval.requested", 2).await;
    assert_eq!(requested[1]["tool"], "files.write");
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    drop(sse);
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the page-close cancellation ends the wait")
        .expect("call task joined");
    assert_eq!(code_of(&reply), "approval_cancelled", "{reply}");
    assert_eq!(reply["result"]["structuredContent"]["cause"], "page_closed");
    assert!(!device.config.files_root.join("closed-page.txt").exists());
    let decided_rows = wait_audit_event(&device.config, "approval.decided", 2).await;
    assert_eq!(decided_rows[1]["state"], "cancelled");
    assert_eq!(decided_rows[1]["decision"], "cancelled");
    assert_eq!(decided_rows[1]["reason"], "page_closed");
    let mut cleared = false;
    for _ in 0..200 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["page_present"] == false {
            cleared = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(cleared, "closing /events clears page presence");
}

/// A local-page raw JSON-RPC call through `POST /api/local/mcp` (Caller::Panel).
async fn panel_call(base: &str, origin: &str, name: &str, arguments: Value) -> Value {
    let response = reqwest::Client::new()
        .post(format!("{base}/api/local/mcp"))
        .header("content-type", "application/json")
        .header("origin", origin)
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("the page door answers");
    assert_eq!(
        response.status(),
        200,
        "the local page door answers JSON-RPC"
    );
    let body = response
        .text()
        .await
        .expect("the page door body is readable");
    serde_json::from_str(&body).unwrap_or_else(|error| panic!("JSON-RPC body: {error}: {body}"))
}

// ── Browser takeover/handback and panel-held session protection ──────────────────────────────

#[cfg(unix)]
#[tokio::test]
async fn takeover_transfers_browser_pages_and_blocks_ai_legacy_and_partial_handback_leaves() {
    use summrise_core::{Holder, SessionRef};

    let (server, config, _dir) = approval_server("op-browser-handover");
    relax_policy(&server);
    let now = now_ms();

    let begun = raw_tool(
        &server,
        1,
        "task.begin",
        json!({ "title": "Browser handover" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let task_key = TaskId::parse(&task_id).expect("task id");

    // A terminal session and two browser pages attributed to the task (no Chrome needed: the
    // browser ownership table is seeded directly; a handed-over page is refused before any
    // browser launch).
    let created = raw_tool(
        &server,
        2,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("session id")
        .to_owned();
    for target in ["target-a", "target-b"] {
        let key = format!("browser:{target}");
        server
            .txns
            .attach_session(
                &task_key,
                &SessionRef::new(key.as_str()),
                "browser",
                "browser.open",
                &Holder::install(),
                now,
            )
            .expect("browser session attaches");
        server
            .browser
            .test_seed_owner(target, Holder::install(), Some(task_key.clone()), None);
    }

    // Takeover moves both page targets and the terminal to the operator.
    let takeover = server
        .operator_takeover(&task_id, None)
        .await
        .expect("takeover");
    assert_eq!(takeover["state"], "handed_over");
    for target in ["target-a", "target-b"] {
        let owner = server.browser.owner_of(target).expect("seeded owner");
        assert_eq!(
            owner.holder,
            Holder::panel(),
            "page {target} moved to panel"
        );
        assert_eq!(owner.task.as_ref(), Some(&task_key));
    }
    assert_eq!(
        server
            .terminal
            .holder_of(&SessionId::parse(&session).unwrap()),
        Some(Holder::panel())
    );

    // AI cannot drive a handed-over page, either through a normal call or through a legacy txn
    // (whose caller has no task, which used to skip the task-match check).
    let direct = raw_tool(
        &server,
        3,
        "browser.navigate",
        json!({ "target": "target-a", "url": "https://example.invalid/" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        direct["result"]["isError"], true,
        "AI refused handed-over page: {direct}"
    );
    assert_eq!(code_of(&direct), "session_not_owned", "{direct}");
    let legacy = server
        .txns
        .begin(Holder::install(), "legacy bypass attempt", None, None, now)
        .expect("legacy txn")
        .id()
        .clone();
    let bypass = raw_tool(
        &server,
        4,
        "browser.navigate",
        json!({ "target": "target-a", "url": "https://example.invalid/", "txn": legacy.as_str() }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        bypass["result"]["isError"], true,
        "legacy-txn bypass refused: {bypass}"
    );
    assert_eq!(code_of(&bypass), "session_not_owned", "{bypass}");

    // Partial handback: only target-a goes back; target-b and the terminal stay with the
    // operator while the task resumes. The AI must not reach either of those.
    let handback = server
        .operator_handback(&task_id, Some(&["browser:target-a".to_owned()]))
        .await
        .expect("partial handback");
    assert_eq!(handback["state"], "running");
    assert_eq!(
        server.browser.owner_of("target-a").expect("owner").holder,
        Holder::install()
    );
    assert_eq!(
        server.browser.owner_of("target-b").expect("owner").holder,
        Holder::panel(),
        "an unselected page stays with the operator"
    );
    assert_eq!(
        server
            .terminal
            .holder_of(&SessionId::parse(&session).unwrap()),
        Some(Holder::panel()),
        "an unselected terminal stays with the operator"
    );
    let ai_page = raw_tool(
        &server,
        5,
        "browser.navigate",
        json!({ "target": "target-b", "url": "https://example.invalid/" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        ai_page["result"]["isError"], true,
        "AI refused panel-held page: {ai_page}"
    );
    assert_eq!(code_of(&ai_page), "session_not_owned", "{ai_page}");
    let ai_terminal = raw_tool(
        &server,
        6,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-on-panel-session\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        ai_terminal["result"]["isError"], true,
        "AI refused a panel-held task terminal after partial handback: {ai_terminal}"
    );
    assert!(
        code_of(&ai_terminal) == "session_not_owned"
            || text_of(&ai_terminal).contains("session_not_owned"),
        "the terminal refusal names the ownership rule: {ai_terminal}"
    );
    assert_eq!(
        server
            .terminal
            .holder_of(&SessionId::parse(&session).unwrap()),
        Some(Holder::panel()),
        "the refused write did not move the session"
    );
    let lines = audit_lines_of(&config);
    let handover = lines
        .iter()
        .find(|row| row["event"] == "handover" && row["mode"] == "takeover")
        .expect("takeover audit row");
    assert_eq!(handover["to"]["holder_kind"], "panel");
    let browser_row = handover["sessions"]
        .as_array()
        .and_then(|sessions| {
            sessions
                .iter()
                .find(|session| session["session_id"] == "browser:target-a")
        })
        .expect("the handover row lists the page it really moved");
    assert_eq!(browser_row["to"]["holder_kind"], "panel");
}

#[tokio::test]
async fn partial_takeover_keeps_unselected_page_from_ai_legacy_calls_and_shutdown() {
    use summrise_core::{Holder, SessionRef};

    let (server, _config, _dir) = approval_server("op-partial-takeover-browser");
    relax_policy(&server);
    let now = now_ms();
    let begun = raw_tool(
        &server,
        1,
        "task.begin",
        json!({ "title": "Partial browser takeover" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let task_key = TaskId::parse(&task_id).expect("task id");
    for target in ["target-a", "target-b"] {
        server
            .txns
            .attach_session(
                &task_key,
                &SessionRef::new(format!("browser:{target}").as_str()),
                "browser",
                "browser.open",
                &Holder::install(),
                now,
            )
            .expect("browser session attaches");
        server
            .browser
            .test_seed_owner(target, Holder::install(), Some(task_key.clone()), None);
    }

    // B1: partial takeover moves only target-a; target-b stays AI-owned but the task is handed
    // over, so the AI's legacy txn (no task scope) must not reach target-b.
    let takeover = server
        .operator_takeover(&task_id, Some(&["browser:target-a".to_owned()]))
        .await
        .expect("partial takeover");
    assert_eq!(takeover["state"], "handed_over");
    assert_eq!(
        server.browser.owner_of("target-a").expect("owner").holder,
        Holder::panel()
    );
    let legacy = server
        .txns
        .begin(
            Holder::install(),
            "legacy partial takeover bypass",
            None,
            None,
            now,
        )
        .expect("legacy txn")
        .id()
        .clone();
    let bypass = raw_tool(
        &server,
        2,
        "browser.navigate",
        json!({ "target": "target-b", "url": "https://example.invalid/", "txn": legacy.as_str() }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        bypass["result"]["isError"], true,
        "B1 legacy navigate blocked: {bypass}"
    );
    assert_eq!(code_of(&bypass), "task_session_mismatch", "{bypass}");

    // B2: the AI's browser.shutdown must not destroy the operator-held page (or the task's
    // remaining page); every ownership row stays, and the operator may still shut down.
    let shutdown = raw_tool(
        &server,
        3,
        "browser.shutdown",
        json!({}),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        shutdown["result"]["isError"], true,
        "B2 AI shutdown blocked: {shutdown}"
    );
    assert_eq!(code_of(&shutdown), "session_not_owned", "{shutdown}");
    assert_eq!(
        server.browser.owner_of("target-a").expect("owner").holder,
        Holder::panel(),
        "the operator's page survived the AI's shutdown attempt"
    );
    assert!(
        server.browser.owner_of("target-b").is_some(),
        "the task's page survived"
    );
    assert!(
        server
            .browser
            .shutdown_refusal(&crate::capabilities::browser::TargetScope {
                holder: Some(&Holder::panel()),
                task: None,
                session: None,
            })
            .await
            .is_none(),
        "the operator may still shut the browser down"
    );
}

#[tokio::test]
async fn task_list_and_begin_key_reattach_detached_task() {
    let (server, _config, _dir) = approval_server("op-resume-list-begin");
    relax_policy(&server);
    let key = "resume-list-begin-key";
    let begun = raw_tool(
        &server,
        1,
        "task.begin",
        json!({ "title": "Resume via list and key", "key": key }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let task_key = TaskId::parse(&task_id).expect("task id");

    // Detached as if the AI connection went away.
    assert!(server
        .txns
        .mark_task_detached(&task_key, now_ms())
        .is_some());
    assert!(server.txns.task(&task_key).expect("task").ai_detached);

    // R6: task.list by the same holder attaches the task and answers it attached.
    let listed = raw_tool(&server, 2, "task.list", json!({}), None, Caller::Owner).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let text = text_of(&listed);
    let json: Value = serde_json::from_str(text).expect("task.list json");
    assert_eq!(
        json["tasks"][0]["ai_detached"], false,
        "task.list clears ai_detached in its answer: {json}"
    );
    assert!(!server.txns.task(&task_key).expect("task").ai_detached);

    // Detach again; a task.begin replay with the same key attaches it as well.
    assert!(server
        .txns
        .mark_task_detached(&task_key, now_ms())
        .is_some());
    let replay = raw_tool(
        &server,
        3,
        "task.begin",
        json!({ "title": "Resume via list and key", "key": key }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(replay["result"]["isError"], false, "{replay}");
    assert_eq!(
        json_of(&replay)["task_id"],
        task_id,
        "the key replayed the task"
    );
    assert!(
        !server.txns.task(&task_key).expect("task").ai_detached,
        "task.begin key replay clears ai_detached"
    );
}

// ── M1: window-global browser.shutdown applies task attribution ──────────────────────────────

fn operator_scope(holder: &summrise_core::Holder) -> crate::capabilities::browser::TargetScope<'_> {
    crate::capabilities::browser::TargetScope {
        holder: Some(holder),
        task: None,
        session: None,
    }
}

async fn begin_task_for(server: &DeviceServer, id: u64, title: &str) -> (String, TaskId) {
    let begun = raw_tool(
        server,
        id,
        "task.begin",
        json!({ "title": title }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let key = TaskId::parse(&task_id).expect("task id");
    (task_id, key)
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_guard_refuses_terminal_only_takeover_page_and_other_tasks_page() {
    use summrise_core::{Holder, SessionRef};

    let (server, _config, _dir) = approval_server("op-shutdown-task-attribution");
    relax_policy(&server);
    let now = now_ms();

    // (a) Terminal-only takeover: the task's browser page stays AI-owned while the task is
    // handed over; AI shutdown must not destroy that page even though no panel-owned page remains.
    let (task_h, task_h_key) = begin_task_for(&server, 1, "Terminal-only takeover").await;
    let term = raw_tool(
        &server,
        2,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        Some(json!({ "task": task_h })),
        Caller::Owner,
    )
    .await;
    assert_eq!(term["result"]["isError"], false, "{term}");
    let terminal = json_of(&term)["id"]
        .as_str()
        .expect("session id")
        .to_owned();
    server
        .txns
        .attach_session(
            &task_h_key,
            &SessionRef::new(terminal.as_str()),
            "terminal",
            "terminal.create",
            &Holder::install(),
            now,
        )
        .expect("terminal attaches");
    server.browser.test_seed_owner(
        "target-h",
        Holder::install(),
        Some(task_h_key.clone()),
        None,
    );
    let takeover = server
        .operator_takeover(&task_h, Some(&[format!("terminal:{terminal}")]))
        .await
        .expect("terminal-only takeover");
    assert_eq!(takeover["state"], "handed_over");
    assert_eq!(
        server
            .browser
            .owner_of("target-h")
            .expect("page row")
            .holder,
        Holder::install(),
        "the unselected page stays AI-owned while the task is handed over"
    );
    let shutdown = raw_tool(
        &server,
        3,
        "browser.shutdown",
        json!({}),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        shutdown["result"]["isError"], true,
        "M1 terminal-only AI shutdown refused: {shutdown}"
    );
    assert_eq!(code_of(&shutdown), "task_session_mismatch", "{shutdown}");
    assert!(
        server.browser.owner_of("target-h").is_some(),
        "the handed-over task's page survived the AI's shutdown"
    );
    assert!(
        server
            .browser
            .shutdown_refusal(&operator_scope(&Holder::panel()))
            .await
            .is_none(),
        "the operator may still shut the browser down"
    );

    // (b) Partial takeover where the operator then closes its own page: only the handed-over
    // task's remaining AI-owned page is left, and AI shutdown is still refused.
    let (task_p, task_p_key) =
        begin_task_for(&server, 4, "Partial takeover then operator close").await;
    for target in ["target-p-a", "target-p-b"] {
        server
            .txns
            .attach_session(
                &task_p_key,
                &SessionRef::new(format!("browser:{target}").as_str()),
                "browser",
                "browser.open",
                &Holder::install(),
                now,
            )
            .expect("browser session attaches");
        server
            .browser
            .test_seed_owner(target, Holder::install(), Some(task_p_key.clone()), None);
    }
    server
        .operator_takeover(&task_p, Some(&["browser:target-p-a".to_owned()]))
        .await
        .expect("partial takeover");
    assert_eq!(
        server.browser.owner_of("target-p-a").expect("owner").holder,
        Holder::panel()
    );
    server.browser.test_remove_owner("target-p-a"); // operator closed its own page
    let shutdown = raw_tool(
        &server,
        5,
        "browser.shutdown",
        json!({}),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        shutdown["result"]["isError"], true,
        "M1 shutdown refused after panel page closed: {shutdown}"
    );
    assert_eq!(code_of(&shutdown), "task_session_mismatch", "{shutdown}");
    assert!(
        server.browser.owner_of("target-p-b").is_some(),
        "the task's remaining page survived"
    );

    // (c) T1-bound shutdown cannot destroy T2's page; the operator still may.
    let (task_1, task_1_key) = begin_task_for(&server, 6, "Task one").await;
    let (_task_2, task_2_key) = begin_task_for(&server, 7, "Task two").await;
    server
        .browser
        .test_seed_owner("target-t1", Holder::install(), Some(task_1_key), None);
    server.browser.test_seed_owner(
        "target-t2",
        Holder::install(),
        Some(task_2_key.clone()),
        None,
    );
    let shutdown = raw_tool(
        &server,
        8,
        "browser.shutdown",
        json!({}),
        Some(json!({ "task": task_1 })),
        Caller::Owner,
    )
    .await;
    assert_eq!(
        shutdown["result"]["isError"], true,
        "T1-bound shutdown cannot destroy T2's page: {shutdown}"
    );
    assert_eq!(code_of(&shutdown), "task_session_mismatch", "{shutdown}");
    assert_eq!(
        server
            .browser
            .owner_of("target-t2")
            .expect("T2 row")
            .task
            .as_ref(),
        Some(&task_2_key),
        "T2's page survived T1's shutdown attempt"
    );
    assert!(
        server
            .browser
            .shutdown_refusal(&operator_scope(&Holder::panel()))
            .await
            .is_none(),
        "the operator may still shut the browser down with both task pages present"
    );
}

// ── M2: late operator-action failures append refusal rows (failpoint tests) ────────────────────

#[cfg(unix)]
#[tokio::test]
async fn operator_end_failure_appends_refusal_row_and_keeps_state() {
    use summrise_core::Holder;

    let (server, config, _dir) = approval_server("op-end-failure");
    relax_policy(&server);
    let now = now_ms();

    // (a) Pre-paused running task: the write-ahead end row is matched by task.end_refused, the
    // task stays running+paused, no holder moved, and no operator.resumed row is invented.
    let (task_a, key_a) = begin_task_for(&server, 1, "Pre-paused end failure").await;
    let term_a = raw_tool(
        &server,
        2,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        Some(json!({ "task": task_a })),
        Caller::Owner,
    )
    .await;
    assert_eq!(term_a["result"]["isError"], false, "{term_a}");
    let sid_a =
        SessionId::parse(json_of(&term_a)["id"].as_str().expect("session id")).expect("session");
    assert!(server.txns.set_task_paused(&key_a, true, now).is_ok());
    crate::mcp::operator::force_end_failure_for(&task_a);
    let error = server
        .operator_end(&task_a, "aborted", Some("try ending paused"))
        .await
        .expect_err("the forced end failure answers an error");
    assert_eq!(error.code, "task_not_owned", "{}", error.message);
    let after_a = server.txns.task(&key_a).expect("task a");
    assert_eq!(after_a.state, TaskState::Running, "the task was not ended");
    assert!(after_a.paused, "the pre-paused task stays paused");
    assert_eq!(
        server.terminal.holder_of(&sid_a),
        Some(Holder::install()),
        "a failed end swapped no holder"
    );
    let lines = audit_lines_of(&config);
    let ended_a = lines
        .iter()
        .find(|row| row["event"] == "task.ended_by_operator" && row["task_id"] == task_a)
        .expect("the write-ahead end row");
    let refused_a = lines
        .iter()
        .find(|row| row["event"] == "task.end_refused" && row["task_id"] == task_a)
        .expect("task.end_refused for the failed end");
    assert_eq!(refused_a["handover_id"], ended_a["handover_id"]);
    assert_eq!(refused_a["cause"], "task_not_owned");
    assert_eq!(refused_a["outcome"], "aborted");
    assert_eq!(refused_a["requested_reason"], "try ending paused");
    assert_eq!(
        lines
            .iter()
            .filter(|row| row["event"] == "task.end_refused" && row["task_id"] == task_a)
            .count(),
        1,
        "one refusal row per failed end"
    );
    assert!(
        !lines
            .iter()
            .any(|row| row["event"] == "operator.resumed" && row["task_id"] == task_a),
        "no pause was added, so no operator.resumed row is emitted"
    );

    // (b) Handed-over task: the same failure leaves the task handed over and the terminal with
    // the operator, and the refusal row matches the write-ahead row.
    let (task_b, key_b) = begin_task_for(&server, 3, "Handed-over end failure").await;
    let term_b = raw_tool(
        &server,
        4,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        Some(json!({ "task": task_b })),
        Caller::Owner,
    )
    .await;
    assert_eq!(term_b["result"]["isError"], false, "{term_b}");
    let sid_b =
        SessionId::parse(json_of(&term_b)["id"].as_str().expect("session id")).expect("session");
    server
        .operator_takeover(&task_b, None)
        .await
        .expect("takeover");
    assert_eq!(server.terminal.holder_of(&sid_b), Some(Holder::panel()));
    crate::mcp::operator::force_end_failure_for(&task_b);
    let error = server
        .operator_end(&task_b, "completed", Some("try ending handed over"))
        .await
        .expect_err("the forced end failure answers an error");
    assert_eq!(error.code, "task_not_owned", "{}", error.message);
    let after_b = server.txns.task(&key_b).expect("task b");
    assert_eq!(
        after_b.state,
        TaskState::HandedOver,
        "the handed-over task stays handed over"
    );
    assert_eq!(
        server.terminal.holder_of(&sid_b),
        Some(Holder::panel()),
        "the operator keeps the terminal after the failed end"
    );
    let lines = audit_lines_of(&config);
    let ended_b = lines
        .iter()
        .find(|row| row["event"] == "task.ended_by_operator" && row["task_id"] == task_b)
        .expect("the write-ahead end row for b");
    let refused_b = lines
        .iter()
        .find(|row| row["event"] == "task.end_refused" && row["task_id"] == task_b)
        .expect("task.end_refused for b");
    assert_eq!(refused_b["handover_id"], ended_b["handover_id"]);
    assert_eq!(refused_b["cause"], "task_not_owned");
    assert_eq!(refused_b["outcome"], "completed");
    // A retry without the failpoint ends normally and writes no second refusal row.
    let ended = server
        .operator_end(&task_b, "completed", Some("retry succeeds"))
        .await
        .expect("the retry ends the task");
    assert_eq!(ended["state"], "completed");
    let after_retry = audit_lines_of(&config);
    assert_eq!(
        after_retry
            .iter()
            .filter(|row| row["event"] == "task.end_refused" && row["task_id"] == task_b)
            .count(),
        1,
        "the successful retry adds no refusal row"
    );
    assert_eq!(
        after_retry
            .iter()
            .filter(|row| row["event"] == "task.ended_by_operator" && row["task_id"] == task_b)
            .count(),
        2,
        "the retry writes its own committed end row"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn takeover_handover_failure_appends_refusal_and_rolls_back() {
    use summrise_core::{Holder, SessionRef};

    let (server, config, _dir) = approval_server("op-handover-failure");
    relax_policy(&server);
    let now = now_ms();
    let (task_id, task_key) = begin_task_for(&server, 1, "Handover failure").await;
    let term = raw_tool(
        &server,
        2,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        Some(json!({ "task": task_id })),
        Caller::Owner,
    )
    .await;
    assert_eq!(term["result"]["isError"], false, "{term}");
    let sid =
        SessionId::parse(json_of(&term)["id"].as_str().expect("session id")).expect("session");
    server
        .txns
        .attach_session(
            &task_key,
            &SessionRef::new("browser:target-f"),
            "browser",
            "browser.open",
            &Holder::install(),
            now,
        )
        .expect("browser session attaches");
    server
        .browser
        .test_seed_owner("target-f", Holder::install(), Some(task_key.clone()), None);

    crate::mcp::operator::force_handover_failure_for(&task_id);
    let error = server
        .operator_takeover(&task_id, None)
        .await
        .expect_err("the forced handover_task failure answers an error");
    assert_eq!(error.code, "task_ended", "{}", error.message);
    assert_eq!(error.status, 409);

    // Runtime rollback: terminal and browser page are back with the AI, the task is running, and
    // nothing claims it was handed over.
    assert_eq!(
        server.terminal.holder_of(&sid),
        Some(Holder::install()),
        "the terminal holder rolled back"
    );
    let owner = server
        .browser
        .owner_of("target-f")
        .expect("browser owner row");
    assert_eq!(
        owner.holder,
        Holder::install(),
        "the browser page rolled back"
    );
    assert_eq!(owner.task.as_ref(), Some(&task_key));
    let task = server.txns.task(&task_key).expect("task");
    assert_eq!(task.state, TaskState::Running);
    assert!(task.handed_to.is_none());

    // Audit: write-ahead `handover` row matched by `handover.refused`, pause rolled back, no
    // `task.handed_over` row.
    let lines = audit_lines_of(&config);
    let handover = lines
        .iter()
        .find(|row| row["event"] == "handover" && row["task_id"] == task_id)
        .expect("the write-ahead handover row");
    let refused = lines
        .iter()
        .find(|row| row["event"] == "handover.refused" && row["task_id"] == task_id)
        .expect("handover.refused for the failed handover_task");
    assert_eq!(refused["handover_id"], handover["handover_id"]);
    assert_eq!(refused["reason"], "task_ended");
    assert_eq!(refused["mode"], "takeover");
    assert!(
        lines
            .iter()
            .any(|row| row["event"] == "operator.paused" && row["task_id"] == task_id),
        "the takeover paused the task"
    );
    assert!(
        lines
            .iter()
            .any(|row| row["event"] == "operator.resumed" && row["task_id"] == task_id),
        "the failed takeover resumed the task"
    );
    assert!(
        !lines
            .iter()
            .any(|row| row["event"] == "task.handed_over" && row["task_id"] == task_id),
        "no task.handed_over row for a failed takeover"
    );

    // The failpoint is one-shot and the rollback left the task take-over-able.
    let retry = server
        .operator_takeover(&task_id, None)
        .await
        .expect("takeover succeeds after the failed attempt");
    assert_eq!(retry["state"], "handed_over");
    assert_eq!(server.terminal.holder_of(&sid), Some(Holder::panel()));
    assert_eq!(
        server.browser.owner_of("target-f").expect("owner").holder,
        Holder::panel()
    );
}

// ── Page-plane terminal.read long-poll cancellation ─────────────────────────────────────────

/// One raw JSON-RPC call through the local page door (`POST /api/local/mcp`), with optional
/// `_meta.summrise` (used to bind the page's long-poll read to its task).
async fn page_call_meta(
    base: &str,
    origin: &str,
    name: &str,
    arguments: Value,
    meta: Option<Value>,
) -> Value {
    let mut params = json!({ "name": name, "arguments": arguments });
    if let Some(meta) = meta {
        params["_meta"] = json!({ "summrise": meta });
    }
    let response = reqwest::Client::new()
        .post(format!("{base}/api/local/mcp"))
        .header("content-type", "application/json")
        .header("origin", origin)
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": params
            })
            .to_string(),
        )
        .send()
        .await
        .expect("the page door answers");
    assert_eq!(
        response.status(),
        200,
        "the local page door answers JSON-RPC"
    );
    let body = response
        .text()
        .await
        .expect("the page door body is readable");
    serde_json::from_str(&body).unwrap_or_else(|error| panic!("JSON-RPC body: {error}: {body}"))
}

fn text_json(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text result: {reply}"));
    serde_json::from_str(text).unwrap_or_else(|error| panic!("{error}: {text}"))
}

#[cfg(unix)]
#[tokio::test]
async fn operator_cancel_wakes_page_terminal_read_long_poll_and_end_succeeds() {
    let device = start("op-cancel-longpoll").await;
    let base = device_base(&device);
    let origin = device_origin(&device);

    // The page begins a task and opens a terminal session in it.
    let begun = panel_call(
        &base,
        &origin,
        "task.begin",
        json!({ "title": "Cancel a page long-poll" }),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task = text_json(&begun);
    let task_id = task["task_id"].as_str().expect("task id").to_owned();
    // `/bin/cat` is a quiet PTY child: it emits nothing until written to, so the read below
    // really waits for its full `wait_ms` instead of returning on an initial `/bin/sh` prompt.
    let created = panel_call(
        &base,
        &origin,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/cat", "rows": 24, "cols": 80 }),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let terminal = text_json(&created);
    let session = terminal["id"].as_str().expect("session id").to_owned();

    // A page-plane long-poll `terminal.read {wait_ms:15000}` bound to the task. It waits on the
    // terminal; only `CallControl` cancellation can wake it before the 15 s timeout.
    let read = tokio::spawn({
        let base = base.clone();
        let origin = origin.clone();
        let session = session.clone();
        let task_id = task_id.clone();
        async move {
            let reply = page_call_meta(
                &base,
                &origin,
                "terminal.read",
                json!({ "id": session, "cursor": 0, "wait_ms": 15_000 }),
                Some(json!({ "task": task_id })),
            )
            .await;
            (reply, std::time::Instant::now())
        }
    });
    let mut trace = None;
    for _ in 0..300 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if let Some(call) = snapshot["in_flight"]
            .as_array()
            .and_then(|calls| calls.iter().find(|call| call["tool"] == "terminal.read"))
        {
            trace = call["trace"].as_str().map(str::to_owned);
            if trace.is_some() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let trace = trace.expect("the page read is in flight");

    // The page cancels the call: the route answers 200 `{cancelled:true}` and the long-poll must
    // wake promptly (not after its 15 s wait).
    let started = std::time::Instant::now();
    let (status, cancelled) = http_post(
        &format!("{base}/api/local/operator/calls/{trace}/cancel"),
        &[("origin", origin.as_str())],
        "{}",
    )
    .await;
    assert_eq!(status, 200, "cancel answers 200: {cancelled}");
    assert_eq!(cancelled["cancelled"], true, "{cancelled}");
    assert_eq!(cancelled["tool"], "terminal.read", "{cancelled}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "the cancel route answers promptly: {:?}",
        started.elapsed()
    );

    let (reply, finished_at) = tokio::time::timeout(std::time::Duration::from_secs(5), read)
        .await
        .expect("the long-poll read wakes on cancel instead of waiting 15 s")
        .expect("the read task joins");
    let waited = finished_at.saturating_duration_since(started);
    assert!(
        waited < std::time::Duration::from_secs(2),
        "the read returned promptly after cancel, not after its 15 s wait (took {waited:?})"
    );
    assert_eq!(reply["result"]["isError"], true, "cancelled read: {reply}");
    let facts = &reply["result"]["structuredContent"];
    assert_eq!(facts["code"], "cancelled", "{reply}");
    assert_eq!(facts["cause"], "caller_cancelled", "{reply}");
    assert_eq!(facts["may_have_run"], false, "{reply}");
    assert_eq!(facts["cancelled"], true, "{reply}");
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("cancelled")),
        "the refusal text names the cancellation: {reply}"
    );

    // In-flight drops immediately after the cancelled call unwinds.
    let mut drained = false;
    for _ in 0..100 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.is_empty())
        {
            drained = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(drained, "the cancelled read left the in-flight table");

    // Pause and end the task: no 409 calls_in_flight, the end commits promptly.
    let (status, paused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "scope": "task", "task_id": task_id, "paused": true })),
    )
    .await;
    assert_eq!(status, 200, "pause answers: {paused}");
    let end_started = std::time::Instant::now();
    let (status, ended) = http_post(
        &format!("{base}/api/local/operator/tasks/{task_id}/end"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "outcome": "completed", "reason": "long poll cancelled" })),
    )
    .await;
    assert_eq!(
        status, 200,
        "operator end succeeds after the cancelled read: {ended}"
    );
    assert_eq!(ended["state"], "completed", "{ended}");
    assert!(
        end_started.elapsed() < std::time::Duration::from_secs(2),
        "operator end does not wait on a cancelled long poll: {ended}"
    );
}

// ── A2: approval capability of `/events` viewers (no silent park) ───────────────────────────

#[tokio::test]
async fn approval_gate_fails_fast_when_only_no_approval_viewers_are_present() {
    let (server, config, _dir) = approval_server("op-no-approval-surface");
    ask_for_runs_and_file_writes(&server);
    let audit = server.audit.clone();

    // The 2.2.14+ read-only workbench connects without an approval card: present, not capable.
    let workbench = server
        .operator()
        .enter_page_viewer_with(audit.clone(), None, false);
    assert!(server.operator().presence.is_present());
    assert!(!server.operator().presence.approval_capable());

    // An Ask fails fast with the named refusal: no pending approval, no requested row, no wait.
    let started = std::time::Instant::now();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        raw_tool(
            &server,
            1,
            "files.write",
            json!({ "path": "no-surface.txt", "content": "x" }),
            None,
            Caller::Owner,
        ),
    )
    .await
    .expect("the no-approval surface refuses immediately instead of parking");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "the refusal took {:?}",
        started.elapsed()
    );
    assert_eq!(code_of(&reply), "approval_unavailable", "{reply}");
    let facts = &reply["result"]["structuredContent"];
    assert_eq!(facts["cause"], "no_approval_surface", "{reply}");
    assert_eq!(facts["retryable"], false, "{reply}");
    assert_eq!(facts["approval_required"], false, "{reply}");
    let message = facts["message"].as_str().unwrap_or("");
    assert!(
        message.contains("no approval card") && message.contains("ask_tools"),
        "the refusal names the missing approval card and the policy to clear: {message}"
    );
    assert_eq!(
        server.operator().approvals.pending_count(),
        0,
        "no pending approval is created"
    );
    assert!(!config.files_root.join("no-surface.txt").exists());
    assert_eq!(
        count_audit_event(&config, "approval.requested"),
        0,
        "no approval.requested row is audited"
    );
    assert_eq!(
        server.operator().calls.count(),
        0,
        "the refused call left no in-flight entry"
    );

    // A legacy approval-capable viewer alongside the workbench restores the pending flow.
    let legacy = server.operator().enter_page_viewer(audit.clone(), None);
    assert!(server.operator().presence.approval_capable());
    let server2 = server.clone();
    let call = tokio::spawn(async move {
        raw_tool(
            &server2,
            2,
            "files.write",
            json!({ "path": "legacy-with-workbench.txt", "content": "ok" }),
            None,
            Caller::Owner,
        )
        .await
    });
    wait_pending(&server, 1).await;
    let pending = server.operator().approvals.list(None)["pending"][0].clone();
    let approval_id = pending["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    let claimed = server
        .operator()
        .approvals
        .claim_decision(&approval_id, Decision::AllowOnce, now_ms())
        .expect("decision accepted");
    server
        .operator()
        .approvals
        .finish_decision(&claimed, now_ms())
        .expect("decision committed");
    let reply = call.await.expect("call task joined");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(config.files_root.join("legacy-with-workbench.txt").exists());
    drop(legacy);
    assert!(!server.operator().presence.approval_capable());

    // A pending approval cannot be decided once the last approval-capable viewer closes, even
    // though the workbench viewer keeps the page present: it cancels `page_closed` promptly.
    let legacy = server.operator().enter_page_viewer(audit.clone(), None);
    let server2 = server.clone();
    let call = tokio::spawn(async move {
        raw_tool(
            &server2,
            3,
            "files.write",
            json!({ "path": "pending-legacy-close.txt", "content": "x" }),
            None,
            Caller::Owner,
        )
        .await
    });
    wait_pending(&server, 1).await;
    wait_audit_event(&config, "approval.requested", 2).await;
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    drop(legacy);
    assert!(
        server.operator().presence.is_present(),
        "the no-approval workbench viewer is still present"
    );
    assert!(!server.operator().presence.approval_capable());
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the pending cancels when the last capable viewer closes")
        .expect("call task joined");
    assert_eq!(code_of(&reply), "approval_cancelled", "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["cause"], "page_closed",
        "{reply}"
    );
    assert!(!config.files_root.join("pending-legacy-close.txt").exists());

    // With only the no-approval workbench viewer remaining, the next Ask fails fast again.
    let reply = raw_tool(
        &server,
        4,
        "files.write",
        json!({ "path": "after-legacy.txt", "content": "x" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(code_of(&reply), "approval_unavailable", "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["cause"], "no_approval_surface",
        "{reply}"
    );
    assert_eq!(server.operator().approvals.pending_count(), 0);
    assert!(!config.files_root.join("after-legacy.txt").exists());
    drop(workbench);
    assert!(!server.operator().presence.is_present());
}

#[tokio::test]
async fn events_approval_ui_zero_is_present_but_not_approval_capable_and_legacy_stays_capable() {
    let device = start("op-events-approval-ui").await;
    let base = device_base(&device);
    let origin = device_origin(&device);

    // Ask policy for files.write only (reads and runs.exec stay allowed).
    let (status, updated) = http_post(
        &format!("{base}/api/local/approvals/policy"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "ask_tools": ["files.write"], "expected_revision": 1 })),
    )
    .await;
    assert_eq!(status, 200, "policy update accepted: {updated}");
    assert_eq!(updated["revision"], 2);

    // 1. Legacy `/events` (no approval_ui flag) is approval-capable: an Ask parks and allow_once
    //    runs the exact call once.
    let legacy = reqwest::Client::new()
        .get(format!("{base}/events"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("legacy events stream opens");
    wait_page_present(&base, true).await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let call = tokio::spawn(async move {
        client
            .call_raw(
                "files.write",
                json!({ "path": "legacy.txt", "content": "legacy" }),
            )
            .await
    });
    wait_http_pending(&base, 1).await;
    let (_, list) = http_get(&format!("{base}/api/local/approvals")).await;
    let approval_id = list["pending"][0]["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    let (status, decided) = http_post(
        &format!("{base}/api/local/approvals/{approval_id}/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "allow_once" })),
    )
    .await;
    assert_eq!(status, 200, "legacy page decision accepted: {decided}");
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the legacy approved call finished")
        .expect("call task joined");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(device.config.files_root.join("legacy.txt").exists());

    // 2. The 2.2.14+ workbench connects with `approval_ui=0`. Alongside the legacy viewer the
    //    Ask still parks: any approval-capable viewer preserves the flow.
    let workbench = reqwest::Client::new()
        .get(format!("{base}/events?approval_ui=0"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("workbench events stream opens");
    wait_page_viewers(&base, 2).await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let call = tokio::spawn(async move {
        client
            .call_raw(
                "files.write",
                json!({ "path": "both.txt", "content": "both" }),
            )
            .await
    });
    wait_http_pending(&base, 1).await;
    let (_, list) = http_get(&format!("{base}/api/local/approvals")).await;
    let approval_id = list["pending"][0]["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    let (status, _decided) = http_post(
        &format!("{base}/api/local/approvals/{approval_id}/decision"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "decision": "allow_once" })),
    )
    .await;
    assert_eq!(status, 200);
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the call with a capable viewer finished")
        .expect("call task joined");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(device.config.files_root.join("both.txt").exists());

    // 3. Closing the legacy viewer while a pending approval waits cancels it `page_closed`
    //    promptly even though the no-approval workbench keeps the page present.
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let call = tokio::spawn(async move {
        client
            .call_raw(
                "files.write",
                json!({ "path": "pending-legacy-close.txt", "content": "x" }),
            )
            .await
    });
    wait_http_pending(&base, 1).await;
    wait_audit_event(&device.config, "approval.requested", 3).await;
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    drop(legacy);
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the pending cancels when the last capable viewer closes")
        .expect("call task joined");
    assert_eq!(code_of(&reply), "approval_cancelled", "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["cause"], "page_closed",
        "{reply}"
    );
    assert!(!device
        .config
        .files_root
        .join("pending-legacy-close.txt")
        .exists());
    // Steps 1 and 2 each audited an `allowed_once` decision; this cancellation is the third row.
    let decided_rows = wait_audit_event(&device.config, "approval.decided", 3).await;
    assert_eq!(decided_rows[2]["state"], "cancelled");
    assert_eq!(decided_rows[2]["reason"], "page_closed");

    // 4. Only the no-approval workbench viewer remains: present, not approval-capable. An Ask
    //    fails fast with `approval_unavailable`/`no_approval_surface`, zero pending rows and no
    //    `approval.requested`/`approval.decided` row — it does not park until the TTL.
    wait_page_present(&base, true).await;
    wait_page_viewers(&base, 1).await;
    let requested_before = count_audit_event(&device.config, "approval.requested");
    assert_eq!(requested_before, 3);
    let decided_before = count_audit_event(&device.config, "approval.decided");
    assert_eq!(decided_before, 3);
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let started = std::time::Instant::now();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.call_raw(
            "files.write",
            json!({ "path": "fast-refusal.txt", "content": "x" }),
        ),
    )
    .await
    .expect("the no-approval workbench refuses immediately instead of parking");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "fast refusal took {:?}",
        started.elapsed()
    );
    assert_eq!(code_of(&reply), "approval_unavailable", "{reply}");
    let facts = &reply["result"]["structuredContent"];
    assert_eq!(facts["cause"], "no_approval_surface", "{reply}");
    assert_eq!(facts["retryable"], false, "{reply}");
    assert_eq!(facts["approval_required"], false, "{reply}");
    let message = facts["message"].as_str().unwrap_or("");
    assert!(
        message.contains("no approval card")
            && message.contains("ask_tools")
            && message.contains("browser_actions=ask"),
        "the refusal names the missing approval card and the policy to clear: {message}"
    );
    assert_eq!(
        count_audit_event(&device.config, "approval.requested"),
        requested_before,
        "no approval.requested row is audited"
    );
    assert_eq!(
        count_audit_event(&device.config, "approval.decided"),
        decided_before,
        "no approval transition row is audited"
    );
    let (_, approvals) = http_get(&format!("{base}/api/local/approvals")).await;
    assert_eq!(
        approvals["pending"].as_array().map(Vec::len),
        Some(0),
        "no pending approval is created: {approvals}"
    );
    assert!(!device.config.files_root.join("fast-refusal.txt").exists());

    // 5. Closing the workbench clears presence; a fresh `approval_ui=0` viewer alone still
    //    fails fast (the behavior does not depend on any legacy viewer having existed).
    drop(workbench);
    wait_page_present(&base, false).await;
    let workbench2 = reqwest::Client::new()
        .get(format!("{base}/events?approval_ui=0"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("a fresh workbench events stream opens");
    wait_page_present(&base, true).await;
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.call_raw(
            "files.write",
            json!({ "path": "fresh-workbench.txt", "content": "x" }),
        ),
    )
    .await
    .expect("a fresh no-approval viewer refuses immediately");
    assert_eq!(code_of(&reply), "approval_unavailable", "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["cause"], "no_approval_surface",
        "{reply}"
    );
    drop(workbench2);
}

// ── A1: break-glass stop ─────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn operator_stop_pauses_cancels_pending_calls_is_idempotent_guards_route_and_resumes() {
    let device = start("op-stop").await;
    let base = device_base(&device);
    let origin = device_origin(&device);

    // Ask policy for files.write only, so two AI calls can park as pending approvals.
    let (status, updated) = http_post(
        &format!("{base}/api/local/approvals/policy"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "ask_tools": ["files.write"], "expected_revision": 1 })),
    )
    .await;
    assert_eq!(status, 200, "policy update accepted: {updated}");

    // A legacy approval-capable viewer lets the asks park.
    let legacy = reqwest::Client::new()
        .get(format!("{base}/events"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("legacy events stream opens");
    wait_page_present(&base, true).await;

    let mut first = Client::authorized(&device);
    first.initialize().await;
    let call_a = tokio::spawn(async move {
        first
            .call_raw(
                "files.write",
                json!({ "path": "stop-a.txt", "content": "a" }),
            )
            .await
    });
    let mut second = Client::authorized(&device);
    second.initialize().await;
    let call_b = tokio::spawn(async move {
        second
            .call_raw(
                "files.write",
                json!({ "path": "stop-b.txt", "content": "b" }),
            )
            .await
    });
    wait_http_pending(&base, 2).await;
    wait_http_in_flight(&base, 2).await;

    // Route security: the state-changing stop requires the exact local Origin and same-origin
    // fetch metadata; refusals happen before any state change (nothing paused, cancelled, audited).
    for (headers, label) in [
        (Vec::new(), "no Origin"),
        (vec![("origin", "http://evil.example")], "foreign Origin"),
        (
            vec![("sec-fetch-site", "cross-site")],
            "cross-site fetch metadata",
        ),
    ] {
        let (status, refused) =
            http_post(&format!("{base}/api/local/operator/stop"), &headers, "").await;
        assert_eq!(status, 403, "{label} stop refused: {refused}");
    }
    let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
    assert_eq!(
        snapshot["operator_paused"], false,
        "a refused stop changes nothing: {snapshot}"
    );
    assert_eq!(snapshot["in_flight"].as_array().map(Vec::len), Some(2));

    // One stop: pause all, cancel both pending approvals and both in-flight calls, report counts.
    let started = std::time::Instant::now();
    let (status, stopped) = post_stop(&base, origin.as_str()).await;
    assert_eq!(status, 200, "stop answers 200: {stopped}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "stop answers promptly: {:?}",
        started.elapsed()
    );
    assert_eq!(stopped["v"], 1, "{stopped}");
    assert_eq!(stopped["ok"], true, "{stopped}");
    assert_eq!(stopped["scope"], "all", "{stopped}");
    assert_eq!(stopped["paused"], true, "{stopped}");
    assert_eq!(stopped["changed"], true, "{stopped}");
    assert_eq!(stopped["operator_paused"], true, "{stopped}");
    assert!(
        stopped["revision"]
            .as_u64()
            .is_some_and(|revision| revision >= 1),
        "{stopped}"
    );
    assert_eq!(stopped["approvals_cancelled"], 2, "{stopped}");
    assert_eq!(stopped["calls_cancelled"], 2, "{stopped}");
    assert!(
        stopped["at_ms"].as_i64().is_some_and(|at| at > 0),
        "{stopped}"
    );

    // Both calls wake promptly and refuse as cancelled; neither file is written.
    for (label, call) in [("a", call_a), ("b", call_b)] {
        let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
            .await
            .unwrap_or_else(|_| panic!("call {label} was woken by the stop"))
            .unwrap_or_else(|_| panic!("call {label} joined"));
        assert_eq!(
            code_of(&reply),
            "approval_cancelled",
            "call {label}: {reply}"
        );
        assert!(!device
            .config
            .files_root
            .join(format!("stop-{label}.txt"))
            .exists());
    }
    let (_, approvals) = http_get(&format!("{base}/api/local/approvals")).await;
    assert_eq!(
        approvals["pending"].as_array().map(Vec::len),
        Some(0),
        "{approvals}"
    );
    let (status, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
    assert_eq!(status, 200, "{snapshot}");
    assert_eq!(snapshot["operator_paused"], true, "{snapshot}");
    assert_eq!(snapshot["page_present"], true, "{snapshot}");
    assert!(
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.is_empty()),
        "no in-flight call is left: {snapshot}"
    );

    // New AI work is refused `operator_paused` until the operator resumes.
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let refused = client.call_raw("files.list", json!({ "path": "." })).await;
    assert_eq!(code_of(&refused), "operator_paused", "{refused}");

    // A second stop is idempotent: already paused → changed:false, same revision, no new cancels.
    let (status, again) = post_stop(&base, origin.as_str()).await;
    assert_eq!(status, 200, "second stop answers 200: {again}");
    assert_eq!(again["changed"], false, "{again}");
    assert_eq!(again["paused"], true, "{again}");
    assert_eq!(again["operator_paused"], true, "{again}");
    assert_eq!(again["revision"], stopped["revision"], "{again}");
    assert_eq!(again["approvals_cancelled"], 0, "{again}");
    assert_eq!(again["calls_cancelled"], 0, "{again}");

    // Resume remains the pause route; AI work resumes.
    let (status, resumed) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "scope": "all", "paused": false })),
    )
    .await;
    assert_eq!(status, 200, "resume answers: {resumed}");
    assert_eq!(resumed["operator_paused"], false, "{resumed}");
    let resumed_call = client.call_raw("files.list", json!({ "path": "." })).await;
    assert_eq!(resumed_call["result"]["isError"], false, "{resumed_call}");

    // Audit: the stop reuses the existing `operator.paused` row (reason `operator_stop`); the
    // resume is `operator.resumed`; both cancelled approvals are `approval.decided` rows.
    let paused_rows = wait_audit_event(&device.config, "operator.paused", 1).await;
    assert_eq!(paused_rows[0]["scope"], "local", "{}", paused_rows[0]);
    assert_eq!(
        paused_rows[0]["reason"], "operator_stop",
        "{}",
        paused_rows[0]
    );
    assert_eq!(paused_rows[0]["paused"], true, "{}", paused_rows[0]);
    assert_eq!(
        paused_rows[0]["operator_paused"], true,
        "{}",
        paused_rows[0]
    );
    assert_eq!(
        wait_audit_event(&device.config, "operator.resumed", 1)
            .await
            .len(),
        1
    );
    let decided_rows = wait_audit_event(&device.config, "approval.decided", 2).await;
    assert!(
        decided_rows.iter().all(|row| row["state"] == "cancelled"),
        "both pending approvals were cancelled: {decided_rows:?}"
    );
    drop(legacy);
}

#[cfg(unix)]
#[tokio::test]
async fn operator_stop_while_already_paused_still_cancels_in_flight_calls() {
    let device = start("op-stop-already-paused").await;
    let base = device_base(&device);
    let origin = device_origin(&device);

    // A long-running allowed call (the fixture's relaxed policy does not ask for runs.exec).
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let call = tokio::spawn(async move {
        client
            .call_raw(
                "runs.exec",
                json!({
                    "command": "sh",
                    "args": ["-c", "sleep 30"],
                    "timeout_ms": 30_000
                }),
            )
            .await
    });
    wait_http_in_flight_tool(&base, "runs.exec").await;

    // Pause all through the existing pause route: in-flight calls finish by default, so the long
    // call stays in flight while the device is already paused.
    let (status, paused) = http_post(
        &format!("{base}/api/local/operator/pause"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "scope": "all", "paused": true, "reason": "before stop" })),
    )
    .await;
    assert_eq!(status, 200, "pause answers: {paused}");
    assert_eq!(paused["operator_paused"], true, "{paused}");
    let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
    assert!(
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.iter().any(|call| call["tool"] == "runs.exec")),
        "the paused device still has the long call in flight: {snapshot}"
    );

    // Stop while already paused: changed:false, but the in-flight call is still cancelled.
    let stopped_at = std::time::Instant::now();
    let (status, stopped) = post_stop(&base, origin.as_str()).await;
    assert_eq!(status, 200, "stop answers 200: {stopped}");
    assert!(
        stopped_at.elapsed() < std::time::Duration::from_secs(2),
        "stop answers promptly: {:?}",
        stopped_at.elapsed()
    );
    assert_eq!(stopped["changed"], false, "already paused: {stopped}");
    assert_eq!(stopped["paused"], true, "{stopped}");
    assert_eq!(stopped["operator_paused"], true, "{stopped}");
    assert_eq!(stopped["calls_cancelled"], 1, "{stopped}");
    assert_eq!(stopped["approvals_cancelled"], 0, "{stopped}");

    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("the in-flight runs.exec call stops instead of sleeping 30 s")
        .expect("call task joined");
    assert_eq!(reply["result"]["isError"], true, "cancelled run: {reply}");
    assert_eq!(code_of(&reply), "cancelled", "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["cause"], "caller_cancelled",
        "{reply}"
    );
    assert_eq!(
        reply["result"]["structuredContent"]["cancelled"], true,
        "{reply}"
    );
    let mut drained = false;
    for _ in 0..100 {
        let (_, snapshot) = http_get(&format!("{base}/api/local/operator")).await;
        if snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.is_empty())
        {
            drained = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(drained, "the cancelled call left the in-flight table");
}

// ── Operator clear-tests: remove ended release/acceptance probes only ────────────────────────

async fn clear_tests_begin(
    device: &Device,
    title: &str,
    client_name: Option<&str>,
) -> (Client, String) {
    let mut client = Client::authorized(device).with_manual_task();
    if let Some(name) = client_name {
        client = client.with_header("X-Summrise-Client-Name", name);
    }
    client.initialize().await;
    let begun = client
        .call_raw("task.begin", json!({ "title": title }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task.begin answers the id")
        .to_owned();
    (client, task_id)
}

async fn clear_tests_end(client: &mut Client, task_id: &str) {
    let ended = client
        .call_raw(
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
}

#[tokio::test]
async fn clear_tests_route_removes_only_ended_release_and_r3_probes() {
    let device = start("op-clear-tests").await;
    let base = device_base(&device);
    let origin = device_origin(&device);

    // Ended test tasks: the release-probe client (with a title that does not look like a probe),
    // a probe-client task with a `Release probe …` title, and an `R-3 … probe` title run under a
    // real client. A real ended task that merely starts with `Release`, a title-only
    // `Release probe …` with no probe client, the unrelated real task and a running probe must
    // all survive a clear.
    let (mut release_client, release_id) = clear_tests_begin(
        &device,
        "Release probe 2.2.19",
        Some("Summrise Release Probe 2.2.19"),
    )
    .await;
    clear_tests_end(&mut release_client, &release_id).await;
    let (mut r3_client, r3_id) = clear_tests_begin(
        &device,
        "R-3 2026-12-29 real DSH attribution probe (2.2.19)",
        None,
    )
    .await;
    clear_tests_end(&mut r3_client, &r3_id).await;
    let (mut attributed_client, attributed_id) = clear_tests_begin(
        &device,
        "Nightly verification",
        Some("Summrise Release Probe 2.2.19"),
    )
    .await;
    clear_tests_end(&mut attributed_client, &attributed_id).await;
    let (mut real_client, real_id) = clear_tests_begin(&device, "TAPD 文档上传F盘", None).await;
    clear_tests_end(&mut real_client, &real_id).await;
    let (mut release_notes_client, release_notes_id) =
        clear_tests_begin(&device, "Release notes 2.2.22", None).await;
    clear_tests_end(&mut release_notes_client, &release_notes_id).await;
    let (mut title_only_client, title_only_id) =
        clear_tests_begin(&device, "Release probe 2.2.19", None).await;
    clear_tests_end(&mut title_only_client, &title_only_id).await;
    let (_running_client, running_id) = clear_tests_begin(
        &device,
        "Release live probe 2.2.19",
        Some("Summrise Release Probe 2.2.19"),
    )
    .await;

    // The route is loopback + same-origin and takes exactly `{}`.
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/tasks/clear-tests"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(status, 403, "missing Origin refused: {refused}");
    let (status, refused) = http_post(
        &format!("{base}/api/local/operator/tasks/clear-tests"),
        &[("origin", origin.as_str())],
        &post_body(json!({ "all": true })),
    )
    .await;
    assert_eq!(status, 400, "extra fields refused: {refused}");
    let (status, _) = http_get(&format!("{base}/api/local/tasks?limit=64")).await;
    assert_eq!(status, 200);

    let (status, cleared) = http_post(
        &format!("{base}/api/local/operator/tasks/clear-tests"),
        &[("origin", origin.as_str())],
        "{}",
    )
    .await;
    assert_eq!(status, 200, "clear-tests accepted: {cleared}");
    assert_eq!(cleared["ok"], json!(true));
    assert_eq!(cleared["cleared"], json!(3), "{cleared}");
    assert_eq!(cleared["kept_running"], json!(1), "{cleared}");
    let cleared_ids: Vec<&str> = cleared["task_ids"]
        .as_array()
        .expect("task_ids array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for id in [&release_id, &r3_id, &attributed_id] {
        assert!(
            cleared_ids.contains(&id.as_str()),
            "cleared {id}: {cleared}"
        );
    }

    // The page list keeps the real task and the running probe, dropping only the three ended
    // probes; the task records themselves are gone from memory.
    let (status, list) = http_get(&format!("{base}/api/local/tasks?limit=64")).await;
    assert_eq!(status, 200, "{list}");
    let listed: Vec<&str> = list["tasks"]
        .as_array()
        .expect("tasks array")
        .iter()
        .filter_map(|task| task["task_id"].as_str())
        .collect();
    for id in [&release_id, &r3_id, &attributed_id] {
        assert!(
            !listed.contains(&id.as_str()),
            "cleared task {id} still listed: {list}"
        );
    }
    assert!(listed.contains(&real_id.as_str()), "real task kept: {list}");
    assert!(
        listed.contains(&release_notes_id.as_str()),
        "real Release… task kept: {list}"
    );
    assert!(
        listed.contains(&title_only_id.as_str()),
        "unattributed Release probe title kept: {list}"
    );
    assert!(
        listed.contains(&running_id.as_str()),
        "running Release probe kept: {list}"
    );

    let rows = wait_audit_event(&device.config, "operator.tasks_cleared", 1).await;
    assert_eq!(rows[0]["count"], json!(3), "{rows:?}");
    assert_eq!(rows[0]["kept_running"], json!(1), "{rows:?}");
    let audited: Vec<&str> = rows[0]["task_ids"]
        .as_array()
        .expect("audited task_ids")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for id in [&release_id, &r3_id, &attributed_id] {
        assert!(audited.contains(&id.as_str()), "audited {id}: {rows:?}");
    }

    // A second clear is a no-op for the still-running probe and still audits the attempt.
    let (status, again) = http_post(
        &format!("{base}/api/local/operator/tasks/clear-tests"),
        &[("origin", origin.as_str())],
        "{}",
    )
    .await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["cleared"], json!(0), "{again}");
    assert_eq!(again["kept_running"], json!(1), "{again}");
    let rows = wait_audit_event(&device.config, "operator.tasks_cleared", 2).await;
    assert_eq!(rows[1]["count"], json!(0), "{rows:?}");
}

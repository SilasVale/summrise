//! Task API + C binding (`_meta.summrise`), auto tasks, legacy-end refusal and expiry attribution
//! through the real MCP doors (rmcp `/mcp` and the raw JSON-RPC `handle`).

use super::super::*;
use super::fixture::*;
use super::helpers::*;

/// A `tools/call` on the rmcp `/mcp` client with an optional `_meta.summrise` object. No fixture
/// transaction is injected: task-bound calls must ride their own task.
async fn call_meta(
    client: &mut Client,
    name: &str,
    arguments: Value,
    meta: Option<Value>,
) -> Value {
    let mut params = json!({ "name": name, "arguments": arguments });
    if let Some(meta) = meta {
        params["_meta"] = json!({ "summrise": meta });
    }
    let response = client.request("tools/call", params).await;
    assert_eq!(response.status(), 200, "a tools/call is answered");
    message_json(response).await
}

fn answer_json(message: &Value) -> Value {
    serde_json::from_str(text_of(message)).expect("the tool answer is JSON")
}

fn assert_code(message: &Value, expected: &str) {
    assert_eq!(message["result"]["isError"], true, "{message}");
    assert_eq!(
        message["result"]["structuredContent"]["code"], expected,
        "{message}"
    );
}

fn console_caller<'a>(token_id: &'a str, scopes: &'a [String]) -> Caller<'a> {
    Caller::Console {
        token_id,
        scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    }
}

#[tokio::test]
async fn c_binding_flow_attributes_sessions_plan_steps_and_refuses_after_end() {
    let device = start("mcp-task-binding-flow").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // 1. `task.begin`: bare title/plan (bare strings accepted), explicit key, 5-minute idle
    //    bound; the clientInfo captured at initialize is the task's client attribution.
    let begun = call_meta(
        &mut client,
        "task.begin",
        json!({
            "title": "Fix checkout",
            "plan": ["Read code", "Patch"],
            "key": "flow-1",
            "idle_timeout_ms": 300_000
        }),
        None,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let begin = answer_json(&begun);
    let task_id = begin["task_id"]
        .as_str()
        .expect("task.begin answers the id")
        .to_owned();
    assert_eq!(begin["state"], "running");
    assert_eq!(begin["plan"][0]["title"], "Read code");
    assert_eq!(begin["plan"][1]["title"], "Patch");
    assert!(
        begin.get("txn").is_none(),
        "D11: no txn in a task answer: {begin}"
    );

    let status = answer_json(
        &call_meta(
            &mut client,
            "task.status",
            json!({ "task_id": task_id }),
            None,
        )
        .await,
    );
    assert_eq!(status["state"], "running");
    assert_eq!(status["client"]["name"], "device-test");
    assert_eq!(status["client"]["version"], "0.1.0");
    assert_eq!(status["idle_timeout_ms"], 300_000);

    // 2. A session created inside the task is task-owned and attaches on create.
    let created = call_meta(
        &mut client,
        "terminal.create",
        json!({ "kind": "pty" }),
        None,
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created = answer_json(&created);
    let session = created["id"]
        .as_str()
        .expect("terminal.create answers the session id")
        .to_owned();
    let written = call_meta(
        &mut client,
        "terminal.write",
        json!({ "id": session, "data": "echo task-bound\n" }),
        None,
    )
    .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let status = answer_json(
        &call_meta(
            &mut client,
            "task.status",
            json!({ "task_id": task_id }),
            None,
        )
        .await,
    );
    let sessions = status["sessions"].as_array().expect("sessions is an array");
    assert_eq!(sessions.len(), 1, "{status}");
    assert_eq!(sessions[0]["id"], json!(session));
    assert_eq!(sessions[0]["kind"], "terminal");
    assert_eq!(sessions[0]["tool"], "terminal.create");
    assert_eq!(sessions[0]["state"], "open");
    assert!(status["calls"].as_u64().expect("calls") >= 2, "{status}");

    // 3. `task.update` sets the plan; a call with `_meta.plan_step` records the step and the
    //    audit row carries task_id + plan_step + client.
    let updated = call_meta(
        &mut client,
        "task.update",
        json!({ "task_id": task_id, "plan": [{ "title": "Read code" }, { "title": "Patch" }, { "title": "Test" }] }),
        None,
    )
    .await;
    assert_eq!(updated["result"]["isError"], false, "{updated}");
    let listed = call_meta(
        &mut client,
        "files.list",
        json!({ "path": "." }),
        Some(json!({ "task": task_id, "plan_step": 1 })),
    )
    .await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let status = answer_json(
        &call_meta(
            &mut client,
            "task.status",
            json!({ "task_id": task_id }),
            None,
        )
        .await,
    );
    assert_eq!(status["current_step"], 1, "{status}");
    assert_eq!(status["plan"].as_array().expect("plan").len(), 3);

    let lines = audit_lines(&device);
    let list_begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "files.list" && line["event"] == "begin")
        .expect("the step call has a begin row");
    assert_eq!(list_begin["task_id"], json!(task_id), "{list_begin}");
    assert_eq!(list_begin["plan_step"], 1, "{list_begin}");
    assert_eq!(list_begin["client_name"], "device-test", "{list_begin}");
    assert_eq!(list_begin["client_version"], "0.1.0", "{list_begin}");
    // 4. `plan_step` not an index of this task's plan is the tool-level refusal with the count.
    let bad_step = call_meta(
        &mut client,
        "files.list",
        json!({ "path": "." }),
        Some(json!({ "task": task_id, "plan_step": 9 })),
    )
    .await;
    assert_code(&bad_step, "plan_step_invalid");
    assert_eq!(
        bad_step["result"]["structuredContent"]["plan_steps"], 3,
        "{bad_step}"
    );

    // 5. An id this device did not mint is task_unknown (never echoed).
    let bad_task = call_meta(
        &mut client,
        "files.list",
        json!({ "path": "." }),
        Some(json!({ "task": "task-not-minted" })),
    )
    .await;
    assert_code(&bad_task, "task_unknown");

    // 6. D6/D11 + H2: `txn.*` are internal legacy machinery, refused at the AI door before
    //    dispatch; they never reach the task, and only `task.end` ends it. No txn name leaks.
    let task_txn = lines
        .iter()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "end")
        .and_then(|line| line["txn"].as_str())
        .expect("the task.begin end row carries the task's internal txn")
        .to_owned();
    for legacy in ["txn.abort", "txn.commit"] {
        let refused = call_meta(&mut client, legacy, json!({ "txn": task_txn }), None).await;
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.starts_with(&format!(
                "{legacy}: this internal tool is not available to AI clients"
            )),
            "the AI door refuses the internal tool before dispatch: {refused}"
        );
        assert!(
            message.contains("Task API"),
            "the refusal points at the Task API: {refused}"
        );
        assert!(
            !refused.to_string().contains(&task_txn),
            "the refusal never echoes the txn id: {refused}"
        );
    }
    let status = answer_json(
        &call_meta(
            &mut client,
            "task.status",
            json!({ "task_id": task_id }),
            None,
        )
        .await,
    );
    assert_eq!(
        status["state"], "running",
        "legacy ends changed nothing: {status}"
    );

    // 7. `task.end` answers the receipt; a later call naming the task is task_ended, while
    //    `task.status` still reads the retained record (B3).
    let ended = call_meta(
        &mut client,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed", "reason": "done" }),
        None,
    )
    .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    let receipt = answer_json(&ended);
    assert_eq!(receipt["state"], "completed");
    assert_eq!(receipt["reason"], "done");
    assert_eq!(receipt["sessions"], 1);
    assert!(receipt["calls"].as_u64().expect("calls") >= 3, "{receipt}");

    let after = call_meta(
        &mut client,
        "files.list",
        json!({ "path": "." }),
        Some(json!({ "task": task_id })),
    )
    .await;
    assert_code(&after, "task_ended");
    assert_eq!(after["result"]["structuredContent"]["state"], "completed");

    let read_back = call_meta(
        &mut client,
        "task.status",
        json!({ "task_id": task_id }),
        None,
    )
    .await;
    assert_eq!(read_back["result"]["isError"], false, "{read_back}");
    assert_eq!(answer_json(&read_back)["state"], "completed");

    // 8. A session bound to the ended task refuses a plain call with task_ended too.
    let stale = call_meta(
        &mut client,
        "terminal.write",
        json!({ "id": session, "data": "late\n" }),
        None,
    )
    .await;
    assert_code(&stale, "task_ended");

    // 9. The task's session close emits `task.session` closed; closing does not end its task.
    let _ = call_meta(
        &mut client,
        "terminal.close",
        json!({ "id": session }),
        None,
    )
    .await;

    // 10. `_meta` shape errors are protocol-level -32602 naming the field, never a value.
    let malformed = call_meta(
        &mut client,
        "files.list",
        json!({ "path": "." }),
        Some(json!({ "SENTINEL_KEY": 1 })),
    )
    .await;
    assert_eq!(malformed["error"]["code"], -32602, "{malformed}");
    let message = malformed["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        message.contains("params._meta.summrise.SENTINEL_KEY"),
        "{message:?}"
    );
    assert!(!message.contains("SENTINEL_VALUE"), "{message:?}");
}

#[tokio::test]
async fn raw_handle_parse_meta_attributes_stamped_client_and_rejects_malformed_before_audit() {
    let (server, config, _dir) = console_server("task-raw-meta");

    let before = audit_lines_of(&config).len();
    // A non-object `_meta` is `-32602` before any tool runs or any row is written.
    let bad = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "files.list", "arguments": { "path": "." }, "_meta": 7 }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    assert_eq!(
        audit_lines_of(&config).len(),
        before,
        "no audit row for -32602"
    );

    // `task.begin` with `_meta.summrise.task` is malformed: begin creates the task it rides.
    let refused_begin = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "task.begin",
                    "arguments": { "title": "x" },
                    "_meta": { "summrise": { "task": "task-0123456789abcdef-abc-1" } }
                }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(refused_begin["error"]["code"], -32602, "{refused_begin}");

    // F5: a raw door never trusts a caller-supplied `_meta.summrise.client`; attribution comes
    // from the verified door (Owner → `本机 AI`), while the remaining `_meta` still parses.
    let begun = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "task.begin",
                    "arguments": { "title": "Raw task", "plan": ["only step"] },
                    "_meta": { "summrise": { "client": { "name": "DSH", "version": "9.1" } } }
                }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer");
    let task_id = task["task_id"].as_str().expect("task id").to_owned();
    assert_eq!(task["plan"][0]["title"], "only step");

    let status = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "task.status",
                    "arguments": { "task_id": task_id },
                    "_meta": { "summrise": { "client": { "name": "DSH", "version": "9.1" } } }
                }
            }),
            Caller::Owner,
        )
        .await;
    let status: Value = serde_json::from_str(text_of(&status)).expect("status answer");
    assert_eq!(
        status["client"]["name"], "本机 AI",
        "raw door attribution comes from the verified door, not the payload: {status}"
    );
    assert!(
        status["client"].get("version").is_none(),
        "the caller-supplied version is ignored too: {status}"
    );

    // Raw `handle` with no connection clientInfo falls back to `本机 AI` on AI doors.
    let listed = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "task.list", "arguments": {} }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let lines = audit_lines_of(&config);
    let list_begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "task.list" && line["event"] == "begin")
        .expect("task.list begin row");
    assert_eq!(list_begin["client_name"], "本机 AI", "{list_begin}");
}

#[tokio::test]
async fn task_bounds_and_outcomes_are_bounded_and_never_echoed() {
    let device = start("mcp-task-bounds").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // Idle timeout out of the 5m..2h bounds is an argument error (-32602).
    let too_short = call_meta(
        &mut client,
        "task.begin",
        json!({ "title": "x", "idle_timeout_ms": 1_000 }),
        None,
    )
    .await;
    assert_eq!(too_short["error"]["code"], -32602, "{too_short}");
    let too_long = call_meta(
        &mut client,
        "task.begin",
        json!({ "title": "x", "idle_timeout_ms": 999_999_999 }),
        None,
    )
    .await;
    assert_eq!(too_long["error"]["code"], -32602, "{too_long}");

    let begun = call_meta(
        &mut client,
        "task.begin",
        json!({ "title": "Bounds" }),
        None,
    )
    .await;
    let task_id = answer_json(&begun)["task_id"]
        .as_str()
        .expect("id")
        .to_owned();

    // An invalid `outcome` is a bounded `-32602`: the huge value is never echoed.
    let sentinel = "SENTINEL_OUTCOME_".repeat(500);
    let refused = call_meta(
        &mut client,
        "task.end",
        json!({ "task_id": task_id, "outcome": sentinel }),
        None,
    )
    .await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let text = refused.to_string();
    assert!(
        !text.contains("SENTINEL_OUTCOME"),
        "no echoed outcome: {text}"
    );

    // Unknown arguments are `-32602` naming the field (closed object).
    let unknown = call_meta(
        &mut client,
        "task.begin",
        json!({ "title": "x", "txn": "alias" }),
        None,
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
    assert!(
        unknown.to_string().contains("txn"),
        "the error names the unknown key: {unknown}"
    );

    // limit 0 is outside 1..=64.
    let bad_limit = call_meta(&mut client, "task.list", json!({ "limit": 0 }), None).await;
    assert_eq!(bad_limit["error"]["code"], -32602, "{bad_limit}");

    // The refused begin/end left the task running.
    let status = answer_json(
        &call_meta(
            &mut client,
            "task.status",
            json!({ "task_id": task_id }),
            None,
        )
        .await,
    );
    assert_eq!(status["state"], "running");
    assert_eq!(status["title"], "Bounds");
}

#[tokio::test]
async fn task_tokens_are_scope_checked_and_foreign_holders_cannot_read_tasks() {
    let (server, config, _bus, _dir) = journaled_server("task-holder-boundary");

    // A token without `task.begin` in its tools is refused (task.* is not control-plane).
    let scopes = vec!["files.read".to_owned()];
    let limited = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "task.begin", "arguments": { "title": "no scope" } }
            }),
            console_caller("tok-limited", &scopes),
        )
        .await;
    assert!(limited.get("error").is_some(), "{limited}");
    assert!(
        server.txns().tasks().is_empty(),
        "a refused token scope created no task"
    );

    // A fleet token is an AI holder: its task carries `fleet token` attribution, and the
    // task.started event has no `txn` field (D11) and is attributed to that holder's task.
    let begin_scopes = vec![
        "task.begin".to_owned(),
        "task.status".to_owned(),
        "task.list".to_owned(),
    ];
    let caller = "a".repeat(64);
    let holder_id = format!("token:tok-1:{caller}");
    let begun = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "task.begin", "arguments": { "title": "Group task", "key": "group-1" } }
            }),
            console_caller(&holder_id, &begin_scopes),
        )
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer");
    let task_id = task["task_id"].as_str().expect("task id").to_owned();
    assert!(
        task_id.starts_with("task-"),
        "a group task id is minted on this target: {task_id}"
    );

    let events = journal_of(&server.bus.clone().expect("journaled server has a bus"));
    let started = events
        .iter()
        .find(|event| event.kind == "task.started")
        .expect("task.started was published");
    assert!(
        started.payload.get("txn").is_none(),
        "D11: task events consumed by the page carry no txn: {}",
        started.payload
    );
    assert_eq!(started.payload["task_id"], json!(task_id));
    assert_eq!(started.payload["client_name"], "fleet token");
    assert_eq!(started.payload["origin"], "api");

    // A different caller's fleet token (same record id, different caller device id) is a
    // different holder: it cannot read my task, and its own list is empty.
    let other_caller = "b".repeat(64);
    let other_holder = format!("token:tok-1:{other_caller}");
    let foreign_status = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "task.status", "arguments": { "task_id": task_id } }
            }),
            console_caller(&other_holder, &begin_scopes),
        )
        .await;
    assert_eq!(
        foreign_status["result"]["isError"], true,
        "{foreign_status}"
    );
    assert_eq!(
        foreign_status["result"]["structuredContent"]["code"], "task_not_owned",
        "{foreign_status}"
    );
    let foreign_list = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "task.list", "arguments": {} }
            }),
            console_caller(&other_holder, &begin_scopes),
        )
        .await;
    let foreign_list: Value = serde_json::from_str(text_of(&foreign_list)).expect("list answer");
    assert_eq!(foreign_list["tasks"], json!([]));

    // Expiry audit rows take attribution from the task's own holder (group scope, fleet token,
    // caller id), not from a local fallback, and the idle reason names the actual bound.
    let lines = audit_lines_of(&config);
    let begin_row = lines
        .iter()
        .find(|line| {
            line["tool"] == "task.begin" && line["event"] == "begin" && line["decision"] == "allow"
        })
        .expect("the allowed task.begin begin row");
    assert_eq!(begin_row["holder_kind"], "token", "{begin_row}");
    assert_eq!(begin_row["scope"], "group", "{begin_row}");
    assert_eq!(begin_row["credential_kind"], "fleet_token", "{begin_row}");
    assert_eq!(begin_row["caller_device_id"], json!(caller), "{begin_row}");

    let task_record = server
        .txns()
        .task(&summrise_core::TaskId::parse(&task_id).expect("id"))
        .expect("the task is in the store");
    let now = crate::http::now_ms();
    let trace = record_task_expiry(
        &server.audit,
        &task_record,
        "the task was idle for 5 minutes",
        now,
    )
    .await;
    let _ = publish_task_event(
        server.bus.as_deref(),
        "task.expired",
        None,
        Some(&trace),
        task_record.ended_event(Some("the task was idle for 5 minutes"), Some(&trace)),
    );
    let lines = audit_lines_of(&config);
    let expiry_begin = lines
        .iter()
        .find(|line| line["tool"] == "task.expired" && line["event"] == "begin")
        .expect("the synthetic expiry begin row");
    assert_eq!(expiry_begin["holder_kind"], "token", "{expiry_begin}");
    assert_eq!(expiry_begin["scope"], "group", "{expiry_begin}");
    assert_eq!(
        expiry_begin["credential_kind"], "fleet_token",
        "{expiry_begin}"
    );
    assert_eq!(
        expiry_begin["caller_device_id"],
        json!(caller),
        "{expiry_begin}"
    );
    assert_eq!(expiry_begin["task_id"], json!(task_id), "{expiry_begin}");
    assert!(
        expiry_begin["args"]
            .as_str()
            .is_some_and(|args| args.contains("5 minutes")),
        "the audit row names the actual idle bound: {expiry_begin}"
    );
    let events = journal_of(&server.bus.clone().expect("bus"));
    let expired = events
        .iter()
        .find(|event| event.kind == "task.expired")
        .expect("task.expired was published");
    assert!(
        expired.subject.is_none(),
        "expiry is attributed by the task, not by a caller subject: {:?}",
        expired.subject
    );
    assert_eq!(expired.payload["reason"], "the task was idle for 5 minutes");
    assert!(expired.payload.get("txn").is_none(), "{}", expired.payload);
}

#[tokio::test]
async fn a_second_connection_does_not_share_the_first_connections_current_task() {
    let device = start("mcp-task-two-sessions").await;
    let mut first = Client::authorized(&device);
    first.initialize().await;
    let begun = call_meta(
        &mut first,
        "task.begin",
        json!({ "title": "First work" }),
        None,
    )
    .await;
    let first_task = answer_json(&begun)["task_id"]
        .as_str()
        .expect("id")
        .to_owned();

    let mut second = Client::authorized(&device);
    second.initialize().await;
    // Hard contract: the second connection has no current task, so its bare work call is
    // refused `task_required` rather than riding the first connection's task.
    let listed = call_meta(&mut second, "files.list", json!({ "path": "." }), None).await;
    assert_eq!(listed["result"]["isError"], true, "{listed}");
    assert_eq!(
        listed["result"]["structuredContent"]["code"], "task_required",
        "{listed}"
    );
    // The second connection begins its own task; that becomes its current task.
    let second_begun = call_meta(
        &mut second,
        "task.begin",
        json!({ "title": "Second work" }),
        None,
    )
    .await;
    assert_eq!(second_begun["result"]["isError"], false, "{second_begun}");
    let second_task = answer_json(&second_begun)["task_id"]
        .as_str()
        .expect("second task id")
        .to_owned();
    assert_ne!(first_task, second_task, "two connections, two tasks");
    let listed = call_meta(&mut second, "files.list", json!({ "path": "." }), None).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");

    let status = call_meta(
        &mut first,
        "task.status",
        json!({ "task_id": first_task }),
        None,
    )
    .await;
    let status = answer_json(&status);
    // The first task was not ridden by the second connection's call; the second connection
    // also cannot accidentally attach its call to the first task.
    let tasks = first
        .request(
            "tools/call",
            json!({ "name": "task.list", "arguments": { "limit": 10 } }),
        )
        .await;
    let tasks = message_json(tasks).await;
    let tasks = answer_json(&tasks);
    assert_eq!(
        tasks["tasks"].as_array().expect("tasks").len(),
        2,
        "each connection's own task is listed once: {tasks}"
    );
    assert_eq!(status["state"], "running");
}

/// A raw JSON-RPC `tools/call` on the in-process server with optional `_meta.summrise`.
async fn raw_call(
    server: &DeviceServer,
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
                "id": 1,
                "method": "tools/call",
                "params": params
            }),
            caller,
        )
        .await
}

/// F1/F2: auto tasks and their events exist only for a call that actually ran. Unknown tools,
/// denied tokens, malformed arguments, plan steps without a bound task, and an unwritable audit
/// log leave zero tasks and zero `task.*` events; a valid call publishes `task.started` and every
/// page-facing event is free of the internal `txn` key.
#[tokio::test]
async fn auto_tasks_are_created_only_after_authorization_validation_and_audit() {
    let (server, config, bus, _dir) = journaled_server("mcp-f1-auto-gate");

    // 1. Unknown tool: protocol `-32602`, no auto task, no task event.
    let unknown = raw_call(&server, "files.nope", json!({}), None, Caller::Owner).await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
    assert!(
        server.txns().tasks().is_empty(),
        "an unknown tool created no task: {:?}",
        server.txns().tasks()
    );

    // 2. A fleet token whose scope does not cover the non-task tool: denied, no auto task.
    let limited_holder = format!("token:tok-limited:{}", "a".repeat(64));
    let limited_scopes = vec!["files.*".to_owned()];
    let denied = raw_call(
        &server,
        "terminal.list",
        json!({}),
        None,
        console_caller(&limited_holder, &limited_scopes),
    )
    .await;
    assert!(
        denied.get("error").is_some() || denied["result"]["isError"] == json!(true),
        "the out-of-scope token is denied: {denied}"
    );
    assert!(
        server.txns().tasks().is_empty(),
        "a denied token created no task: {:?}",
        server.txns().tasks()
    );

    // 3. Malformed arguments on a bare call: the capability's `-32602`, and the auto task is
    //    rolled back before the answer (no ghost task, no task.started, no task binding).
    let malformed = raw_call(&server, "files.read", json!({}), None, Caller::Owner).await;
    assert_eq!(malformed["error"]["code"], -32602, "{malformed}");
    assert!(
        server.txns().tasks().is_empty(),
        "a malformed-arguments call left no ghost task: {:?}",
        server.txns().tasks()
    );
    let after_malformed = raw_call(
        &server,
        "files.list",
        json!({ "path": "." }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        after_malformed["result"]["isError"], false,
        "{after_malformed}"
    );
    let tasks = server.txns().tasks();
    assert_eq!(
        tasks.len(),
        1,
        "the rolled-back task did not become current: {tasks:?}"
    );
    assert!(
        tasks[0].title.starts_with("files.list"),
        "the auto task is titled from the tool: {tasks:?}"
    );

    // 4. A plan step with no current/bound task: `plan_step_invalid`, never a fresh auto task per
    //    attempt (valid, out-of-range and non-integer forms).
    let (empty_server, _empty_config, empty_bus, _empty_dir) =
        journaled_server("mcp-f1-plan-step-no-task");
    for step in [json!(0), json!(9), json!(-1), json!("one")] {
        let refused = raw_call(
            &empty_server,
            "state.get",
            json!({}),
            Some(json!({ "plan_step": step })),
            Caller::Owner,
        )
        .await;
        assert_eq!(
            refused["result"]["isError"], true,
            "plan_step {step} without a task is refused: {refused}"
        );
        assert_eq!(
            refused["result"]["structuredContent"]["code"], "plan_step_invalid",
            "{refused}"
        );
    }
    assert!(
        empty_server.txns().tasks().is_empty(),
        "plan_step with no bound task created no task: {:?}",
        empty_server.txns().tasks()
    );
    assert!(
        journal_of(&empty_bus)
            .iter()
            .all(|event| !event.kind.starts_with("task.")),
        "plan_step without a task published no task event"
    );

    // 5. Unwritable audit log: no auto task, no task event; the audit refusal answers.
    let (audit_server, audit_config, audit_bus, _audit_dir) = journaled_server("mcp-f1-audit-fail");
    std::fs::create_dir_all(audit_config.data.join("events.jsonl"))
        .expect("a directory where the audit log belongs makes it unwritable");
    let refused = raw_call(
        &audit_server,
        "files.list",
        json!({ "path": "." }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(
        refused["error"]["code"], -32603,
        "an unwritable audit log refuses: {refused}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("audit log is not writable")),
        "the refusal names the reason: {refused}"
    );
    assert!(
        audit_server.txns().tasks().is_empty(),
        "audit failure left no task: {:?}",
        audit_server.txns().tasks()
    );
    assert!(
        journal_of(&audit_bus)
            .iter()
            .all(|event| !event.kind.starts_with("task.")),
        "audit failure published no task event"
    );

    // 6. A valid bare call auto-creates its task, publishes `task.started` without `txn`, and
    //    every page-facing call/task event is `txn`-free (the audit row keeps the join key).
    let events = journal_of(&bus);
    let started = events
        .iter()
        .find(|event| event.kind == "task.started")
        .expect("the valid bare call published task.started");
    assert_eq!(started.payload["task_id"], json!(tasks[0].id.as_str()));
    assert!(
        started.payload.get("txn").is_none(),
        "an auto task.started event carries no txn: {}",
        started.payload
    );
    assert!(
        events.iter().any(|event| event.kind == "call.finished"),
        "the valid bare call published its finished event"
    );
    for event in &events {
        assert!(
            !event.payload.to_string().contains("\"txn\""),
            "D11: page-facing event {} carries no txn: {}",
            event.kind,
            event.payload
        );
    }
    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "files.list" && line["event"] == "begin")
        .expect("the call's audit begin row");
    assert_eq!(begin["task_id"], json!(tasks[0].id.as_str()), "{begin}");
    assert!(
        begin["txn"]
            .as_str()
            .is_some_and(|txn| txn.starts_with("txn-")),
        "the audit row keeps the internal transaction join key: {begin}"
    );

    // 7. `_meta.task`/`plan_step` on every task control tool is a named `-32602`, not silently
    //    ignored; none of them creates or changes a task.
    let task_id = tasks[0].id.as_str();
    let task_calls = [
        ("task.begin", json!({ "title": "Meta rejection" })),
        (
            "task.update",
            json!({ "task_id": task_id, "title": "Meta rejection" }),
        ),
        (
            "task.end",
            json!({ "task_id": task_id, "state": "completed" }),
        ),
        ("task.status", json!({ "task_id": task_id })),
        ("task.list", json!({})),
    ];
    for (tool, arguments) in &task_calls {
        for (field, meta) in [
            ("task", json!({ "task": task_id })),
            ("plan_step", json!({ "plan_step": 0 })),
        ] {
            let refused =
                raw_call(&server, tool, arguments.clone(), Some(meta), Caller::Owner).await;
            assert_eq!(
                refused["error"]["code"], -32602,
                "{tool} with meta.{field}: {refused}"
            );
            assert!(
                refused
                    .to_string()
                    .contains(&format!("_meta.summrise.{field}")),
                "{tool} with meta.{field} names the field: {refused}"
            );
        }
    }
    assert_eq!(
        server.txns().tasks().len(),
        1,
        "meta rejections changed no task: {:?}",
        server.txns().tasks()
    );
    let _ = config;
}

/// F1: a schema-valid but semantically malformed bare call creates no task at all. The capability
/// rules that JSON Schema cannot express (terminal cross-field rules, goal sentences, journal day
/// ordering/span) are validated before auto-task creation, so there is no task, no `task.started`,
/// no attached session, no audit row naming a task and no `call.denied` carrying one. The typed
/// `terminal.create.kind` refusal also creates no task while keeping its legacy tool-level shape.
#[tokio::test]
async fn semantic_argument_failures_create_no_auto_task_or_orphan_events() {
    let (server, config, bus, _dir) = journaled_server("mcp-f1-semantic-arguments");

    // 1. `terminal.create` pty+host: schema-valid, capability `Arguments` (-32602).
    let bad_create = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty", "host": "x" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(bad_create["error"]["code"], -32602, "{bad_create}");
    assert!(
        bad_create["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("kind pty takes")),
        "the cross-field refusal names the rule: {bad_create}"
    );
    assert!(
        server.txns().tasks().is_empty(),
        "semantic arguments created no auto task: {:?}",
        server.txns().tasks()
    );
    let events = journal_of(&bus);
    assert!(
        events.iter().all(|event| !event.kind.starts_with("task.")),
        "no task.started or task event: {events:?}"
    );
    let calls: Vec<_> = events
        .iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect();
    assert_eq!(calls.len(), 2, "one call pair: {events:?}");
    assert_eq!(calls[0].kind, "call.started");
    assert_eq!(calls[1].kind, "call.denied");
    for event in &calls {
        assert!(
            event.payload.get("task_id").is_none(),
            "{} carries no phantom task: {}",
            event.kind,
            event.payload
        );
        assert!(
            event.payload.get("txn").is_none(),
            "{} carries no txn: {}",
            event.kind,
            event.payload
        );
    }
    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "terminal.create" && line["event"] == "begin")
        .expect("the refusal has a begin row");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the refusal has an end row");
    assert!(
        begin.get("task_id").is_none() && end.get("task_id").is_none(),
        "audit begin/end agree on no task: {begin} / {end}"
    );
    assert_eq!(end["error_kind"], "arguments", "{end}");

    // 2. `terminal.goal` on the caller's own unbound session with a semantic conflict: adopted
    //    session must not be left attached to a ghost task (and with preflight no task is made).
    let holder = summrise_core::Holder::install();
    let session = server
        .terminal
        .create(
            holder,
            None,
            crate::capabilities::terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the caller's own unbound session starts");
    let session_ref = summrise_core::SessionRef::new(session.as_str());
    let before_goal = journal_of(&bus).len();
    let bad_goal = raw_call(
        &server,
        "terminal.goal",
        json!({ "id": session.as_str(), "action": "clear", "goal": "x" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(bad_goal["error"]["code"], -32602, "{bad_goal}");
    assert!(
        bad_goal["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("action clear takes no goal")),
        "the goal conflict names the rule: {bad_goal}"
    );
    assert!(
        server.txns().tasks().is_empty(),
        "the goal conflict created no ghost auto task: {:?}",
        server.txns().tasks()
    );
    assert!(
        server.txns().session_task(&session_ref).is_none(),
        "the session stayed unbound"
    );
    assert!(
        server.terminal.holder_of(&session).is_some(),
        "the caller's session stayed live"
    );
    let events = journal_of(&bus);
    let tail = &events[before_goal..];
    assert!(
        tail.iter().all(|event| !event.kind.starts_with("task.")),
        "the goal conflict published no task event: {tail:?}"
    );
    let calls: Vec<_> = tail
        .iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect();
    assert_eq!(
        calls.len(),
        2,
        "one call pair for the goal conflict: {tail:?}"
    );
    for event in &calls {
        assert!(
            event.payload.get("task_id").is_none(),
            "the goal refusal carries no phantom task: {}",
            event.payload
        );
    }
    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "terminal.goal" && line["event"] == "begin")
        .expect("the goal refusal has a begin row");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the goal refusal has an end row");
    assert!(
        begin.get("task_id").is_none() && end.get("task_id").is_none(),
        "goal audit begin/end agree on no task: {begin} / {end}"
    );
    assert_eq!(end["error_kind"], "arguments", "{end}");

    // 3. `terminal.create {"kind":"bogus"}`: the legacy typed tool-level refusal (not `-32602`),
    //    and now no auto task either; the audit pair still records `refused`.
    let before_bogus = journal_of(&bus).len();
    let bogus = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "bogus" }),
        None,
        Caller::Owner,
    )
    .await;
    assert!(
        bogus.get("error").is_none(),
        "the unsupported kind stays a tool-level refusal: {bogus}"
    );
    assert_eq!(bogus["result"]["isError"], true, "{bogus}");
    let refusal = text_of(&bogus);
    assert!(
        refusal.contains("not supported")
            && refusal.contains("bogus")
            && refusal.contains("pty")
            && refusal.contains("ssh")
            && refusal.contains("serial"),
        "the typed refusal names the kind and what is supported: {refusal:?}"
    );
    assert!(
        server.txns().tasks().is_empty(),
        "the bogus kind created no auto task: {:?}",
        server.txns().tasks()
    );
    let events = journal_of(&bus);
    let tail = &events[before_bogus..];
    assert!(
        tail.iter().all(|event| !event.kind.starts_with("task.")),
        "the bogus kind published no task event: {tail:?}"
    );
    let calls: Vec<_> = tail
        .iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect();
    assert_eq!(calls.len(), 2, "one call pair for the bogus kind: {tail:?}");
    assert_eq!(calls[1].kind, "call.denied");
    for event in &calls {
        assert!(
            event.payload.get("task_id").is_none(),
            "the bogus kind call carries no phantom task: {}",
            event.payload
        );
    }
    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "terminal.create" && line["event"] == "begin")
        .expect("the bogus kind has a begin row");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the bogus kind has an end row");
    assert!(
        begin.get("task_id").is_none() && end.get("task_id").is_none(),
        "bogus-kind audit begin/end agree on no task: {begin} / {end}"
    );
    assert_eq!(end["error_kind"], "refused", "{end}");

    // 4. Other schema rules stay ordinary `-32602` before any task: a declared `kind` enum
    //    elsewhere (monitor), journal.day's semantic range, and browser.type's byte cap.
    let malformed = [
        (
            "monitor.add",
            json!({ "kind": "bogus", "host": "127.0.0.1", "port": 1 }),
            "kind is not one of the allowed values",
        ),
        (
            "journal.day",
            json!({ "day_start_ms": 5_000, "day_end_ms": 5_000 }),
            "`day_end_ms` must be after `day_start_ms`",
        ),
        (
            "browser.type",
            json!({ "selector": "#name", "text": "é".repeat(4_097) }),
            "text_too_long: the text is 8194 bytes; the cap is 8192 bytes",
        ),
    ];
    for (tool, arguments, expected) in malformed {
        let before = journal_of(&bus).len();
        let refused = raw_call(&server, tool, arguments, None, Caller::Owner).await;
        assert_eq!(refused["error"]["code"], -32602, "{tool}: {refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(expected)),
            "{tool} names the rule {expected:?}: {refused}"
        );
        assert!(
            server.txns().tasks().is_empty(),
            "{tool} created no auto task: {:?}",
            server.txns().tasks()
        );
        let events = journal_of(&bus);
        let tail = &events[before..];
        assert!(
            tail.iter().all(|event| !event.kind.starts_with("task.")),
            "{tool} published no task event: {tail:?}"
        );
        let calls: Vec<_> = tail
            .iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect();
        assert_eq!(calls.len(), 2, "{tool} has one call pair: {tail:?}");
        for event in calls {
            assert!(
                event.payload.get("task_id").is_none(),
                "{tool} carries no phantom task: {}",
                event.payload
            );
        }
    }
}

/// F1 + A6: a null `txn` is not a legacy context and is dropped before validation or dispatch on
/// every tool, including the session-free ambient reads (`host.facts`, `plugins.list`). A bare
/// call to an ambient read creates no task and leaves no running auto task: no `task.started`,
/// no task/txn on the call events or audit halves, and no discarded/orphan task.
#[tokio::test]
async fn null_txn_on_exempt_reads_is_dropped_before_dispatch_without_orphan_task_state() {
    for tool in ["host.facts", "plugins.list"] {
        let label = format!("mcp-f1-null-txn-{}", tool.replace('.', "-"));
        let (server, config, bus, _dir) = journaled_server(&label);
        let called = raw_call(&server, tool, json!({ "txn": null }), None, Caller::Owner).await;
        assert_eq!(called["result"]["isError"], false, "{tool}: {called}");

        // A6: an ambient read leaves no task behind at all.
        let tasks = server.txns().tasks();
        assert!(
            tasks.is_empty(),
            "{tool}: a bare ambient read creates no task: {tasks:?}"
        );

        let events = journal_of(&bus);
        assert!(
            events.iter().all(|event| !event.kind.starts_with("task.")),
            "{tool}: an ambient read publishes no task event: {events:?}"
        );
        let calls: Vec<_> = events
            .iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect();
        assert_eq!(
            calls.len(),
            2,
            "{tool}: one call.started/call.finished pair: {events:?}"
        );
        assert_eq!(calls[0].kind, "call.started", "{tool}");
        assert_eq!(calls[1].kind, "call.finished", "{tool}");
        assert!(
            events.iter().all(|event| event.kind != "call.denied"),
            "{tool}: a valid null-txn call is not denied: {events:?}"
        );
        for event in &events {
            assert!(
                event.payload.get("task_id").is_none(),
                "{tool}: {} names no task: {}",
                event.kind,
                event.payload
            );
            assert!(
                event.payload.get("txn").is_none(),
                "{tool}: page-facing {} carries no txn: {}",
                event.kind,
                event.payload
            );
        }

        let lines = audit_lines_of(&config);
        let begins: Vec<_> = lines
            .iter()
            .filter(|line| line["tool"] == tool && line["event"] == "begin")
            .collect();
        assert_eq!(begins.len(), 1, "{tool}: one audit begin row: {lines:?}");
        let begin = begins[0];
        let ends: Vec<_> = lines
            .iter()
            .filter(|line| line["event"] == "end" && line["id"] == begin["id"])
            .collect();
        assert_eq!(ends.len(), 1, "{tool}: one audit end row: {lines:?}");
        let end = ends[0];
        // The null `txn` was dropped before the gate: no task and no txn join key on either half.
        assert!(
            begin.get("task_id").is_none(),
            "{tool}: no task on the audit begin row: {begin}"
        );
        assert!(
            end.get("task_id").is_none(),
            "{tool}: no task on the audit end row: {end}"
        );
        assert!(
            begin.get("txn").is_none() || begin["txn"].is_null(),
            "{tool}: no txn join key: {begin}"
        );
        assert_eq!(
            begin.get("txn"),
            end.get("txn"),
            "{tool}: both audit halves agree: {begin} / {end}"
        );
        assert_eq!(end["ok"], true, "{tool}: the call succeeded: {end}");
        assert!(
            end.get("error_kind").is_none(),
            "{tool}: a successful call has no error kind: {end}"
        );
    }
}

/// F1: a plugin tool's advertised `inputSchema` is validated before an auto task is created, just
/// like a built-in schema. A malformed plugin call therefore answers `-32602` with no task and
/// never reaches the plugin. A plugin's own rules beyond its advertised schema are not
/// classifiable here (its error is a normal `Refused` and any task it produced stays).
#[tokio::test]
async fn malformed_plugin_tool_arguments_are_refused_before_an_auto_task() {
    let (server, config, _dir, _launcher, _source) =
        server_with_plugin("mcp-f1-plugin-malformed").await;
    for (case, arguments) in [json!({}), json!({ "name": 7 })].into_iter().enumerate() {
        let refused = raw_call(&server, "hello.greet", arguments, None, Caller::Owner).await;
        assert_eq!(refused["error"]["code"], -32602, "case {case}: {refused}");
        let message = refused["error"]["message"]
            .as_str()
            .expect("the refusal has a message");
        assert!(
            message.contains("hello.greet") && message.contains("name"),
            "case {case} names the tool and field: {message}"
        );
        assert!(
            server.txns().tasks().is_empty(),
            "case {case} created no auto task: {:?}",
            server.txns().tasks()
        );
    }
    let lines = audit_lines_of(&config);
    let begins: Vec<_> = lines
        .iter()
        .filter(|line| line["tool"] == "hello.greet" && line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 2, "both refusals are audited: {lines:?}");
    for begin in begins {
        assert!(
            begin.get("task_id").is_none(),
            "a malformed plugin call names no task: {begin}"
        );
    }
    let ends: Vec<_> = lines.iter().filter(|line| line["event"] == "end").collect();
    assert_eq!(ends.len(), 2, "one end row per refusal: {lines:?}");
    for end in ends {
        assert_eq!(end["ok"], false, "{end}");
        assert_eq!(end["error_kind"], "arguments", "{end}");
        assert!(end.get("task_id").is_none(), "{end}");
    }
}

/// F1 audit-gate race: `can_append` passed but the begin line became unwritable. The just-created
/// auto task (with the caller's own session already adopted) is fully rolled back: no ghost task,
/// the session is unbound again and still live, no `task.started`, and the one `call.denied` names
/// no task. No audit row is written because the begin could not be.
#[tokio::test]
async fn audit_gate_failure_rolls_back_auto_task_and_detaches_session() {
    let (server, config, bus, _dir) = journaled_server("mcp-f1-audit-gate-rollback");
    let holder = summrise_core::Holder::install();
    let session = server
        .terminal
        .create(
            holder,
            None,
            crate::capabilities::terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the caller's own unbound session starts");
    let session_ref = summrise_core::SessionRef::new(session.as_str());
    server.audit.fail_next_begin();
    let refused = raw_call(
        &server,
        "terminal.goal",
        json!({
            "id": session.as_str(),
            "action": "set",
            "goal": "audit gate rollback"
        }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(refused["error"]["code"], -32603, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("audit log is not writable")),
        "the refusal names the unwritable audit log: {refused}"
    );
    assert!(
        server.txns().tasks().is_empty(),
        "the audit-gate failure leaves no ghost auto task: {:?}",
        server.txns().tasks()
    );
    assert!(
        server.txns().session_task(&session_ref).is_none(),
        "the adopted session is detached from the rolled-back task"
    );
    assert!(
        server.terminal.holder_of(&session).is_some(),
        "the session itself stays live and unbound"
    );
    let events = journal_of(&bus);
    assert!(
        events.iter().all(|event| !event.kind.starts_with("task.")),
        "no task.started or task event on the audit-gate rollback: {events:?}"
    );
    let denied: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "call.denied")
        .collect();
    assert_eq!(
        denied.len(),
        1,
        "one call.denied on the rollback: {events:?}"
    );
    assert!(
        denied[0].payload.get("task_id").is_none(),
        "the rollback's call.denied names no discarded task: {}",
        denied[0].payload
    );
    assert!(
        events.iter().all(|event| event.kind != "call.started"),
        "no call.started for a call refused before dispatch: {events:?}"
    );
    assert!(
        audit_lines_of(&config).is_empty(),
        "a failed begin wrote no audit row"
    );
}

/// F1: the action card keeps the auto task id from creation onward. A running auto call appears
/// under `for_task` (the page's task detail read) while it is in flight, and a retained failed
/// auto call appears there too with its task id instead of being omitted.
#[tokio::test]
async fn auto_call_cards_bind_running_and_failed_calls_to_the_task() {
    // Running: a bare `terminal.read` parks on the caller's own live session until `wait_ms`.
    let (server, _config, _bus, _dir) = journaled_server("mcp-f1-auto-card-running");
    let holder = summrise_core::Holder::install();
    let session = server
        .terminal
        .create(
            holder,
            None,
            crate::capabilities::terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the caller's session starts");
    let session_id = session.as_str().to_owned();
    let call_server = server.clone();
    let pending = tokio::spawn(async move {
        raw_call(
            &call_server,
            "terminal.read",
            json!({ "id": session_id, "wait_ms": 800 }),
            None,
            Caller::Owner,
        )
        .await
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let running = loop {
        if let Some(task) = server.txns().tasks().first() {
            if let Some(card) = server
                .recent_calls()
                .for_task(&task.id, 8)
                .into_iter()
                .find(|card| card.tool == "terminal.read" && card.state == "running")
            {
                break (task.id.clone(), card);
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the running auto call never appeared under its task"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    assert_eq!(
        running.1.task_id.as_ref(),
        Some(&running.0),
        "the running card carries the auto task id"
    );
    let finished = pending.await.expect("the auto call task joins");
    assert_eq!(finished["result"]["isError"], false, "{finished}");
    let completed = server
        .recent_calls()
        .for_task(&running.0, 8)
        .into_iter()
        .find(|card| card.tool == "terminal.read")
        .expect("the completed auto call is still under its task");
    assert_eq!(completed.state, "completed", "{}", completed.json());
    assert_eq!(completed.task_id.as_ref(), Some(&running.0));

    // Failed: a retained auto task's failed call is under the task with its id.
    let (failed_server, _failed_config, _failed_bus, _failed_dir) =
        journaled_server("mcp-f1-auto-card-failed");
    let failed = raw_call(
        &failed_server,
        "terminal.read",
        json!({ "id": "session-999999" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    let tasks = failed_server.txns().tasks();
    assert_eq!(
        tasks.len(),
        1,
        "a valid-shape refusal keeps its auto task: {tasks:?}"
    );
    let failed_cards = failed_server.recent_calls().for_task(&tasks[0].id, 8);
    assert_eq!(
        failed_cards.len(),
        1,
        "the failed call is under the task: {failed_cards:?}"
    );
    assert_eq!(failed_cards[0].task_id.as_ref(), Some(&tasks[0].id));
    assert_eq!(failed_cards[0].state, "denied");
    assert_eq!(failed_cards[0].error_kind.as_deref(), Some("refused"));
}

/// F5: legacy raw doors (a console grant, a mesh peer, a token without a fleet caller) carry no AI
/// client attribution at all; a caller-supplied `_meta.summrise.client` is ignored on every one of
/// them, so they are never mislabeled `本机 AI` or with the attacker's name.
#[tokio::test]
async fn legacy_doors_carry_no_ai_client_attribution_and_ignore_payload_client() {
    let (server, config, _dir) = console_server("mcp-f5-legacy-attribution");
    let grant = grant_for(&["task.begin", "task.status", "task.list"]);
    let scopes: Vec<String> = ["task.begin", "task.status", "task.list"]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let spoof = Some(json!({ "client": { "name": "DSH", "version": "9.1" } }));

    let mut task_ids = Vec::new();
    for (label, caller) in [
        (
            "legacy-grant-loopback",
            Caller::Granted {
                grant: &grant,
                arrival: Arrival::Loopback,
                peer: None,
                trace: None,
            },
        ),
        (
            "legacy-grant-mesh",
            Caller::Granted {
                grant: &grant,
                arrival: Arrival::Mesh,
                peer: Some("peer-1"),
                trace: None,
            },
        ),
        (
            "legacy-console-token-mesh",
            Caller::Console {
                token_id: "tok-legacy",
                scopes: &scopes,
                allow_destructive: true,
                arrival: Arrival::Mesh,
                trace: None,
            },
        ),
    ] {
        let begun = raw_call(
            &server,
            "task.begin",
            json!({ "title": format!("Legacy {label}") }),
            spoof.clone(),
            caller,
        )
        .await;
        assert_eq!(begun["result"]["isError"], false, "{label}: {begun}");
        let task = answer_json(&begun);
        let task_id = task["task_id"].as_str().expect("task id").to_owned();
        assert!(
            task.get("client").is_none(),
            "{label} carries no client attribution: {task}"
        );
        task_ids.push(task_id);
    }

    // Every task.begin begin row records no client name/version; the spoof never reached audit.
    let lines = audit_lines_of(&config);
    let begins: Vec<_> = lines
        .iter()
        .filter(|line| line["tool"] == "task.begin" && line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 3, "one begin row per legacy door: {lines:?}");
    for begin in begins {
        assert!(
            begin.get("client_name").is_none() && begin.get("client_version").is_none(),
            "a legacy door records no AI client attribution: {begin}"
        );
    }
    // Each task was created under its own legacy holder; read each back with the same caller.
    for (task_id, caller) in [
        (
            task_ids[0].as_str(),
            Caller::Granted {
                grant: &grant,
                arrival: Arrival::Loopback,
                peer: None,
                trace: None,
            },
        ),
        (
            task_ids[1].as_str(),
            Caller::Granted {
                grant: &grant,
                arrival: Arrival::Mesh,
                peer: Some("peer-1"),
                trace: None,
            },
        ),
        (
            task_ids[2].as_str(),
            Caller::Console {
                token_id: "tok-legacy",
                scopes: &scopes,
                allow_destructive: true,
                arrival: Arrival::Mesh,
                trace: None,
            },
        ),
    ] {
        let status = raw_call(
            &server,
            "task.status",
            json!({ "task_id": task_id }),
            None,
            caller,
        )
        .await;
        assert_eq!(status["result"]["isError"], false, "{status}");
        let status = answer_json(&status);
        assert!(
            status.get("client").is_none(),
            "the legacy task has no client attribution: {status}"
        );
    }

    // A hostless fleet token is an AI holder: its raw door still ignores the payload's client
    // and attributes the call to the verified credential fallback (`fleet token`), never `DSH`.
    let fleet_holder = format!("token:tok-fleet:{}", "a".repeat(64));
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Fleet client spoof" }),
        spoof,
        console_caller(&fleet_holder, &scopes),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let fleet_task = answer_json(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": fleet_task }),
        None,
        console_caller(&fleet_holder, &scopes),
    )
    .await;
    assert_eq!(status["result"]["isError"], false, "{status}");
    let status = answer_json(&status);
    assert_eq!(status["client"]["name"], "fleet token", "{status}");
    assert!(
        status["client"].get("version").is_none(),
        "the fallback names no version: {status}"
    );
    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "begin")
        .expect("the fleet task.begin begin row");
    assert_eq!(begin["client_name"], "fleet token", "{begin}");
    assert!(
        begin.get("client_version").is_none(),
        "a fleet token has no client version: {begin}"
    );
}

/// F5 + R3: on `/mcp` the hard contract requires `X-Summrise-Client-*` identity headers on every
/// `tools/call`. `initialize` and `tools/list` stay open, and `initialize.clientInfo` is display
/// observation only: it cannot stand in for the required headers, and when headers are sent they
/// win over it.
#[tokio::test]
async fn rmcp_requires_identity_headers_and_headers_win_over_client_info() {
    let device = start("mcp-f5-identity-headers").await;

    // Handshake without headers still works, and its instructions carry the short SOP.
    let mut anonymous = Client::authorized(&device).without_identity();
    let handshake = anonymous
        .initialize_with_client_info(json!({ "name": "request-client", "version": "2.0" }))
        .await;
    let instructions = handshake["result"]["instructions"]
        .as_str()
        .expect("the initialize result carries instructions");
    assert!(
        instructions.contains("X-Summrise-Client-Id") && instructions.contains("task.begin"),
        "the SOP names identity and the task workflow: {instructions}"
    );
    assert!(
        instructions.len() < 1536,
        "the SOP stays short: {}",
        instructions.len()
    );

    // A tools/call with request-level clientInfo but no headers is refused: clientInfo is not
    // proof and is never a fallback on the enforced door.
    let response = anonymous
        .request(
            "tools/call",
            json!({
                "name": "task.begin",
                "arguments": { "title": "No headers" },
                "_meta": {
                    "io.modelcontextprotocol/clientInfo": {
                        "name": "request-client",
                        "version": "2.0"
                    }
                }
            }),
        )
        .await;
    assert_eq!(response.status(), 200, "the request is answered");
    let message = message_json(response).await;
    assert_eq!(message["result"]["isError"], true, "{message}");
    let data = &message["result"]["structuredContent"];
    assert_eq!(data["code"], "client_identity_required", "{data}");
    assert_eq!(
        data["missing"],
        json!(["X-Summrise-Client-Id", "X-Summrise-Client-Name"]),
        "{data}"
    );
    assert!(
        data["next"]["action"] == "configure_mcp_client" && data["next"]["reconnect"] == true,
        "the refusal says how to fix it: {data}"
    );
    assert!(
        device.config.data.join("events.jsonl").exists(),
        "the refusal is audited"
    );
    let lines = audit_lines(&device);
    let denied = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "begin")
        .expect("the denied task.begin begin row");
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(
        denied.get("client_name").is_none(),
        "no clientInfo fallback attribution is recorded: {denied}"
    );
    let denied_end = lines
        .iter()
        .rev()
        .find(|line| line["event"] == "end" && line["id"] == denied["id"])
        .expect("the denied task.begin end row");
    assert_eq!(
        denied_end["error_kind"], "client_identity_required",
        "{denied_end}"
    );

    // With headers, the verified headers win over initialize.clientInfo and the request-level
    // claim, and the task is attributed to them.
    let mut headered = Client::authorized(&device)
        .with_header("X-Summrise-Client-Id", "hdr-client")
        .with_header("X-Summrise-Client-Name", "Header Client")
        .with_header("X-Summrise-Client-Version", "9.9");
    headered
        .initialize_with_client_info(json!({ "name": "request-client", "version": "2.0" }))
        .await;
    let begun = headered
        .call_raw("task.begin", json!({ "title": "Header wins" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let status = headered
        .call_raw("task.status", json!({ "task_id": task_id }))
        .await;
    let status: Value = serde_json::from_str(text_of(&status)).expect("status answer");
    assert_eq!(status["client"]["name"], "Header Client", "{status}");
    assert_eq!(status["client"]["version"], "9.9", "{status}");
    let lines = audit_lines(&device);
    let begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "begin")
        .expect("the headered task.begin begin row");
    assert_eq!(begin["client_id"], "hdr-client", "{begin}");
    assert_eq!(begin["client_name"], "Header Client", "{begin}");
    assert_eq!(begin["client_version"], "9.9", "{begin}");
}

/// F3/F4: after takeover the effective holder (panel) operates the task's existing sessions,
/// creates new ones under the handed-over task, and closes them; former AI gets
/// `task_handed_over`; session close paths update the task record and emit the real closing tool.
#[tokio::test]
async fn handed_over_task_sessions_are_operable_by_the_new_holder_and_close_paths_track_state() {
    let (server, _config, bus, _dir) = journaled_server("mcp-f3-handover-sessions");
    // The in-process fixture builds the terminal registry the way the device server does; attach
    // the process journal and transaction registry so non-tool close paths announce task.session.
    server.terminal.attach_bus(Arc::clone(&bus));
    server
        .terminal
        .attach_txn_cleanup(Arc::clone(&server.txns), Arc::clone(&server.audit));
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Takeover work" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let created = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = serde_json::from_str::<Value>(text_of(&created)).expect("created answer")["id"]
        .as_str()
        .expect("session id")
        .to_owned();

    // Hand the task over to the local operator (panel).
    server.txns().hand_over_task(
        &summrise_core::TaskId::parse(&task_id).expect("task id parses"),
        &summrise_core::Holder::panel(),
    );
    let meta = Some(json!({ "task": task_id }));

    // Panel operates the AI-created session: read, write, screen.
    let read = raw_call(
        &server,
        "terminal.read",
        json!({ "id": session, "wait_ms": 0 }),
        meta.clone(),
        Caller::Panel,
    )
    .await;
    assert_eq!(read["result"]["isError"], false, "{read}");
    let write = raw_call(
        &server,
        "terminal.write",
        json!({ "id": session, "data": "echo takeover\n" }),
        meta.clone(),
        Caller::Panel,
    )
    .await;
    assert_eq!(write["result"]["isError"], false, "{write}");

    // The former AI owner is refused with the closed handover code.
    let former = raw_call(
        &server,
        "terminal.write",
        json!({ "id": session, "data": "echo nope\n" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(former["result"]["isError"], true, "{former}");
    assert_eq!(
        former["result"]["structuredContent"]["code"], "task_handed_over",
        "{former}"
    );

    // Panel may create a new session under the handed-over task; it is attached and counted.
    let created2 = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty" }),
        meta.clone(),
        Caller::Panel,
    )
    .await;
    assert_eq!(created2["result"]["isError"], false, "{created2}");
    let session2 = serde_json::from_str::<Value>(text_of(&created2)).expect("created answer")["id"]
        .as_str()
        .expect("session id")
        .to_owned();
    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": task_id }),
        None,
        Caller::Panel,
    )
    .await;
    let status = serde_json::from_str::<Value>(text_of(&status)).expect("status answer");
    let sessions = status["sessions"].as_array().expect("status sessions");
    assert_eq!(sessions.len(), 2, "{status}");
    assert!(
        sessions.iter().all(|session| session["state"] == "open"),
        "both sessions are open in the task record: {status}"
    );

    // MCP `terminal.close` records the close and emits `task.session` with the closing tool and
    // the call trace (not the hardcoded creation tool).
    let closed = raw_call(
        &server,
        "terminal.close",
        json!({ "id": session2 }),
        meta.clone(),
        Caller::Panel,
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let close_trace = server
        .recent_calls()
        .for_task(&summrise_core::TaskId::parse(&task_id).unwrap(), 64)
        .iter()
        .find(|card| card.tool == "terminal.close")
        .map(|card| card.trace.clone())
        .expect("the close call is a task card");
    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": task_id }),
        None,
        Caller::Panel,
    )
    .await;
    let status = serde_json::from_str::<Value>(text_of(&status)).expect("status answer");
    let closed_row = status["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .find(|row| row["id"] == json!(session2))
        .expect("the closed session row");
    assert_eq!(closed_row["state"], "closed", "{status}");

    // A non-tool close path (panel/legacy registry close) also updates the task session record
    // and publishes `task.session` closed with the registry lifecycle source.
    let session_id =
        crate::capabilities::terminal::SessionId::parse(&session).expect("session id parses");
    server
        .terminal
        .close(&session_id)
        .await
        .expect("the session closes");
    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": task_id }),
        None,
        Caller::Panel,
    )
    .await;
    let status = serde_json::from_str::<Value>(text_of(&status)).expect("status answer");
    let legacy_row = status["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .find(|row| row["id"] == json!(session))
        .expect("the legacy-closed session row");
    assert_eq!(
        legacy_row["state"], "closed",
        "a non-tool close marks the task session closed: {status}"
    );

    let events = journal_of(&bus);
    let session_events: Vec<&summrise_bus::Envelope> = events
        .iter()
        .filter(|event| event.kind == "task.session")
        .collect();
    let open = session_events
        .iter()
        .find(|event| {
            event.payload["state"] == "open" && event.payload["session_id"] == json!(session2)
        })
        .expect("the panel-created session opened");
    assert_eq!(open.payload["tool"], "terminal.create");
    let tool_close = session_events
        .iter()
        .find(|event| {
            event.payload["state"] == "closed" && event.payload["session_id"] == json!(session2)
        })
        .expect("the MCP close published task.session");
    assert_eq!(tool_close.payload["tool"], "terminal.close");
    assert_eq!(tool_close.payload["call"], json!(close_trace));
    let legacy_close = session_events
        .iter()
        .find(|event| {
            event.payload["state"] == "closed" && event.payload["session_id"] == json!(session)
        })
        .expect("the non-tool close published task.session");
    assert_eq!(legacy_close.payload["tool"], "terminal.close");
    for event in &events {
        assert!(
            !event.payload.to_string().contains("\"txn\""),
            "page-facing event {} carries no txn: {}",
            event.kind,
            event.payload
        );
    }
}

/// Contract §3: one Run is one task Session. A `runs.exec` called under a task attributes the
/// run to it (kind `run`, id `run:<id>`, target `<id>`, tool `runs.exec`) before the call is
/// reported, announces `task.session` open, surfaces in `task.status` sessions, and a detached
/// run that is still running when `task.end` runs is kept alive, not killed.
#[tokio::test]
async fn task_runs_attach_as_sessions_and_task_end_keeps_them_running() {
    let (server, _config, bus, _dir) = journaled_server("mcp-task-runs-keep");
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Run work" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = answer_json(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let meta = Some(json!({ "task": task_id }));
    let started = raw_call(
        &server,
        "runs.exec",
        json!({
            "command": "sh",
            "args": ["-c", "sleep 0.6; printf run-kept"],
            "wait": false
        }),
        meta,
        Caller::Owner,
    )
    .await;
    assert_eq!(started["result"]["isError"], false, "{started}");
    let run = answer_json(&started);
    let run_id = run["id"].as_str().expect("run id").to_owned();
    assert_eq!(run["state"], "accepted", "{run}");
    let session_id = format!("run:{run_id}");

    // The status read (the task detail source) lists the run session with its target and id.
    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": task_id }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(status["result"]["isError"], false, "{status}");
    let status = answer_json(&status);
    let sessions = status["sessions"].as_array().expect("sessions");
    let row = sessions
        .iter()
        .find(|row| row["id"] == json!(session_id))
        .unwrap_or_else(|| panic!("the run session row is listed: {status}"));
    assert_eq!(row["kind"], "run", "{row}");
    assert_eq!(row["tool"], "runs.exec", "{row}");
    assert_eq!(row["target"], json!(run_id), "{row}");
    assert_eq!(row["state"], "open", "{row}");

    // `task.session` open announces the run session; page-facing events carry no txn.
    let events = journal_of(&bus);
    let opened = events
        .iter()
        .find(|event| {
            event.kind == "task.session" && event.payload["session_id"] == json!(session_id)
        })
        .expect("the run attachment published task.session");
    assert_eq!(opened.payload["task_id"], json!(task_id));
    assert_eq!(opened.payload["kind"], "run");
    assert_eq!(opened.payload["target"], json!(run_id));
    assert_eq!(opened.payload["state"], "open");
    assert_eq!(opened.payload["tool"], "runs.exec");

    // Task end keeps the Run (no kill): the detached process finishes normally after the task
    // ended, and its session stays in the retained record.
    let ended = raw_call(
        &server,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    let receipt = answer_json(&ended);
    assert_eq!(
        receipt["sessions"], 1,
        "the run session stays in the task record: {receipt}"
    );
    assert!(
        receipt.get("browser_pages").is_none(),
        "a run-only task has no browser pages to report: {receipt}"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if server
            .runs
            .observe_run(&run_id, 4096)
            .is_some_and(|observed| observed.tail.contains("run-kept"))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "task.end killed or stranded the detached run {run_id}: {:?}",
            server.runs.observe_run(&run_id, 4096).map(|o| o.tail)
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let after = raw_call(
        &server,
        "task.status",
        json!({ "task_id": task_id }),
        None,
        Caller::Owner,
    )
    .await;
    let after = answer_json(&after);
    assert!(
        after["sessions"]
            .as_array()
            .expect("sessions")
            .iter()
            .any(|row| row["id"] == json!(session_id)
                && row["kind"] == "run"
                && row["state"] == "open"),
        "the ended task keeps its run session open: {after}"
    );
    for event in events
        .iter()
        .filter(|event| event.kind.starts_with("task.") || event.kind.starts_with("call."))
    {
        assert!(
            !event.payload.to_string().contains("\"txn\""),
            "page-facing event {} carries no txn: {}",
            event.kind,
            event.payload
        );
    }
}

/// Task end closes the task's browser page sessions and announces each close; an AI end keeps
/// operator/panel-held pages open and never closes them, and a close failure is reported honestly
/// in the receipt (its session stays open and its ownership row stays) instead of claiming it
/// closed. Seeded ownership rows let this run without Chrome.
#[tokio::test]
async fn task_end_closes_ai_browser_sessions_keeps_operator_page_and_reports_failure() {
    use summrise_core::{Holder, SessionRef, TaskId};

    let (server, _config, bus, _dir) = journaled_server("mcp-task-end-browser-sessions");
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Browser work" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = answer_json(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let task_key = TaskId::parse(&task_id).expect("task id");
    let now = crate::http::now_ms();
    for (target, holder) in [
        ("task-page-close", Holder::install()),
        ("task-page-panel", Holder::panel()),
        ("task-page-fail", Holder::install()),
    ] {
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
            .expect("the browser session attaches");
        server
            .browser
            .test_seed_owner(target, holder, Some(task_key.clone()), None);
    }
    server.browser.test_fail_next_task_close("task-page-fail");

    let ended = raw_call(
        &server,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    let receipt = answer_json(&ended);
    assert_eq!(
        receipt["sessions"], 3,
        "closed, kept and failed pages all remain in the task record: {receipt}"
    );
    let pages = &receipt["browser_pages"];
    assert_eq!(
        pages["closed"],
        json!(["task-page-close"]),
        "only the AI-held page closed: {pages}"
    );
    assert_eq!(pages["kept"][0]["target"], "task-page-panel", "{pages}");
    assert_eq!(pages["kept"][0]["reason"], "operator_held", "{pages}");
    assert_eq!(pages["failed"][0]["target"], "task-page-fail", "{pages}");
    assert!(
        pages["failed"][0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("injected task-end close failure")),
        "the close failure is surfaced with its cause: {pages}"
    );

    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": task_id }),
        None,
        Caller::Owner,
    )
    .await;
    let status = answer_json(&status);
    let rows = status["sessions"].as_array().expect("sessions");
    let row = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == json!(format!("browser:{id}")))
            .unwrap_or_else(|| panic!("browser session {id} is in the record: {status}"))
    };
    assert_eq!(row("task-page-close")["state"], "closed", "{status}");
    assert_eq!(
        row("task-page-close")["target"],
        "task-page-close",
        "{status}"
    );
    assert_eq!(row("task-page-panel")["state"], "open", "{status}");
    assert_eq!(row("task-page-fail")["state"], "open", "{status}");
    assert!(
        server.browser.owner_of("task-page-close").is_none(),
        "the closed page's ownership row is forgotten"
    );
    assert!(
        server.browser.owner_of("task-page-panel").is_some(),
        "the operator-held page and its row stay"
    );
    assert!(
        server.browser.owner_of("task-page-fail").is_some(),
        "a page that failed to close keeps its row"
    );

    let events = journal_of(&bus);
    let closed: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "task.session" && event.payload["state"] == "closed")
        .collect();
    assert_eq!(
        closed.len(),
        1,
        "only the page that closed is announced: {events:?}"
    );
    assert_eq!(
        closed[0].payload["session_id"],
        json!("browser:task-page-close")
    );
    assert_eq!(closed[0].payload["task_id"], json!(task_id));
    assert_eq!(closed[0].payload["kind"], "browser");
    assert_eq!(closed[0].payload["tool"], "task.end");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "task.session")
            .count(),
        1,
        "panel-held and failed pages publish no closed event: {events:?}"
    );
    for event in events
        .iter()
        .filter(|event| event.kind.starts_with("task.") || event.kind.starts_with("call."))
    {
        assert!(
            !event.payload.to_string().contains("\"txn\""),
            "page-facing event {} carries no txn: {}",
            event.kind,
            event.payload
        );
    }
}

/// Operator end closes every open browser page session of the task (including one the operator
/// held), marks each closed page closed, announces it with the operator tool name, refreshes the
/// `task` in the answer, and reports a close failure honestly without closing its session.
#[tokio::test]
async fn operator_end_closes_task_browser_sessions_and_refreshes_task() {
    use summrise_core::{Holder, SessionRef, TaskId};

    let (server, _config, bus, _dir) = journaled_server("mcp-operator-end-browser-sessions");
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Operator ends browser work" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = answer_json(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let task_key = TaskId::parse(&task_id).expect("task id");
    let now = crate::http::now_ms();
    for (target, holder) in [
        ("operator-page-close", Holder::install()),
        ("operator-page-fail", Holder::panel()),
    ] {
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
            .expect("the browser session attaches");
        server
            .browser
            .test_seed_owner(target, holder, Some(task_key.clone()), None);
    }
    server
        .browser
        .test_fail_next_task_close("operator-page-fail");
    server
        .operator_pause(
            "task",
            Some(&task_id),
            true,
            Some("pause before operator end"),
        )
        .await
        .expect("the operator pauses the running task");

    let ended = server
        .operator_end(&task_id, "aborted", Some("operator ends the task"))
        .await
        .expect("the operator ends the task");
    assert_eq!(ended["state"], "aborted", "{ended}");
    assert_eq!(
        ended["browser_pages_closed"],
        json!(["operator-page-close"]),
        "{ended}"
    );
    assert_eq!(
        ended["browser_pages"]["closed"],
        json!(["operator-page-close"]),
        "{ended}"
    );
    assert_eq!(ended["browser_pages"]["kept"], json!([]), "{ended}");
    assert_eq!(
        ended["browser_pages"]["failed"][0]["target"], "operator-page-fail",
        "{ended}"
    );
    let rows = ended["task"]["sessions"].as_array().expect("sessions");
    let row = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == json!(format!("browser:{id}")))
            .unwrap_or_else(|| panic!("browser session {id} is in the refreshed task: {ended}"))
    };
    assert_eq!(row("operator-page-close")["state"], "closed", "{ended}");
    assert_eq!(row("operator-page-close")["target"], "operator-page-close");
    assert_eq!(row("operator-page-fail")["state"], "open", "{ended}");
    assert!(
        server.browser.owner_of("operator-page-close").is_none(),
        "the closed page's ownership row is forgotten"
    );
    assert!(
        server.browser.owner_of("operator-page-fail").is_some(),
        "the page that failed to close keeps its ownership row"
    );
    let events = journal_of(&bus);
    let closed: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "task.session" && event.payload["state"] == "closed")
        .collect();
    assert_eq!(
        closed.len(),
        1,
        "only the page that closed is announced: {events:?}"
    );
    assert_eq!(
        closed[0].payload["session_id"],
        json!("browser:operator-page-close")
    );
    assert_eq!(
        closed[0].payload["tool"], "task.ended_by_operator",
        "the close names the operator end: {}",
        closed[0].payload
    );
    assert_eq!(closed[0].payload["task_id"], json!(task_id));
    assert_eq!(closed[0].payload["kind"], "browser");
    assert!(
        closed[0].payload.get("call").is_none(),
        "an operator end has no AI call trace: {}",
        closed[0].payload
    );
    for event in events
        .iter()
        .filter(|event| event.kind.starts_with("task.") || event.kind.starts_with("call."))
    {
        assert!(
            !event.payload.to_string().contains("\"txn\""),
            "page-facing event {} carries no txn: {}",
            event.kind,
            event.payload
        );
    }
}

/// A bare session-creating AI call at its automatic task's session cap rotates to a fresh
/// automatic task instead of failing everyone with `too_many_sessions`; an explicit task at the
/// same cap keeps the named refusal with the limit, and `task.status` exposes the limit.
#[tokio::test]
async fn full_auto_task_rotates_on_next_session_while_explicit_task_refuses_with_limit() {
    use summrise_core::task::{TaskOrigin, MAX_TASK_SESSIONS};

    let (server, config, bus, _dir) = journaled_server("mcp-task-session-cap-rotation");
    let caller_device = "a".repeat(64);
    let holder_id = format!("token:tok-rotate:{caller_device}");
    let scopes = vec!["terminal.create".to_owned()];
    let caller = || console_caller(&holder_id, &scopes);

    // 1. A bare fleet-token call begins the automatic task and attaches its created session.
    let first = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty" }),
        None,
        caller(),
    )
    .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let old = server
        .txns()
        .tasks()
        .into_iter()
        .find(|task| task.origin == TaskOrigin::Auto)
        .expect("the bare call began an auto task");
    assert_eq!(old.sessions.len(), 1, "{:?}", old.sessions);
    let old_holder = old.by.clone();

    // Fill the remaining attribution slots directly on the registry: 127 real terminals are not
    // needed to prove the cap. The last slot still attaches; one more would be refused.
    let now = crate::http::now_ms();
    for index in old.sessions.len()..MAX_TASK_SESSIONS - 1 {
        server
            .txns()
            .attach_session(
                &old.id,
                &summrise_core::SessionRef::new(format!("fake-rotate-{index}")),
                "terminal",
                "terminal.create",
                &old_holder,
                now,
            )
            .expect("a fake session attaches up to the cap");
    }
    // One of the full task's sessions is an open browser page: retirement must close it like any
    // ended task (the browser is not live in this fixture, so no launch is attempted).
    server
        .txns()
        .attach_session(
            &old.id,
            &summrise_core::SessionRef::new("browser:fake-rotate-page"),
            "browser",
            "browser.open",
            &old_holder,
            now,
        )
        .expect("the browser page session fills the last slot");
    assert_eq!(
        server
            .txns()
            .task(&old.id)
            .expect("the full task is retained")
            .sessions
            .len(),
        MAX_TASK_SESSIONS
    );

    // A malformed session-creating call at the cap is refused before any task work: the full
    // auto task stays running/current and no task.expired is published.
    let malformed = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty", "host": "x" }),
        None,
        caller(),
    )
    .await;
    assert_eq!(malformed["error"]["code"], -32602, "{malformed}");
    let old_still = server.txns().task(&old.id).expect("the full task stays");
    assert_eq!(old_still.state.as_str(), "running");
    assert_eq!(
        server.txns().holder_current(&old_holder),
        Some(old.id.clone()),
        "the malformed call did not rotate the full task"
    );
    assert!(
        !journal_of(&bus)
            .iter()
            .any(|event| event.kind == "task.expired"),
        "a refused malformed call publishes no task.expired"
    );

    // 2. The next bare session-creating call retires the full task and continues in a fresh one.
    let second = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty" }),
        None,
        caller(),
    )
    .await;
    assert_eq!(second["result"]["isError"], false, "{second}");
    let second_answer: Value =
        serde_json::from_str(text_of(&second)).expect("the second terminal.create answer");
    let new_session = second_answer["id"].as_str().expect("new session id");

    let old_after = server
        .txns()
        .task(&old.id)
        .expect("the retired auto task stays readable");
    assert_eq!(old_after.state.as_str(), "expired", "{old_after:?}");
    assert_eq!(old_after.origin, TaskOrigin::Auto);
    assert_eq!(old_after.sessions.len(), MAX_TASK_SESSIONS);
    assert_eq!(
        old_after.sessions["browser:fake-rotate-page"].state, "closed",
        "the retired task's open browser page is closed"
    );
    assert!(old_after.ended_by.is_none(), "expiry has no human ender");
    assert!(
        old_after
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("128-session limit")),
        "the expiry reason names the limit: {:?}",
        old_after.reason
    );
    let new_id = server
        .txns()
        .holder_current(&old_holder)
        .expect("the fresh auto task is the holder's current task");
    assert_ne!(new_id, old.id, "the full task is no longer current");
    let new = server.txns().task(&new_id).expect("the fresh task");
    assert_eq!(new.origin, TaskOrigin::Auto);
    assert_eq!(new.state.as_str(), "running");
    assert_eq!(new.by, old_holder);
    assert_eq!(
        new.sessions.len(),
        1,
        "only the new call's session is on the new task"
    );
    assert_eq!(
        new.sessions.values().next().expect("one session").id,
        new_session
    );

    // 3. The old task's `task.expired` audit row/event precede the fresh `task.started`.
    let events = journal_of(&bus);
    let expired_index = events
        .iter()
        .position(|event| {
            event.kind == "task.expired" && event.payload["task_id"] == json!(old.id.as_str())
        })
        .expect("the retired task published task.expired");
    let started_index = events
        .iter()
        .position(|event| {
            event.kind == "task.started" && event.payload["task_id"] == json!(new.id.as_str())
        })
        .expect("the fresh task published task.started");
    assert!(
        expired_index < started_index,
        "the old task expires before the fresh task starts: {events:?}"
    );
    let closed_index = events
        .iter()
        .position(|event| {
            event.kind == "task.session"
                && event.payload["task_id"] == json!(old.id.as_str())
                && event.payload["session_id"] == json!("browser:fake-rotate-page")
                && event.payload["state"] == "closed"
        })
        .expect("the retired task's browser page published a closed task.session");
    assert!(
        closed_index < expired_index,
        "the page closes before the task's task.expired: {events:?}"
    );
    assert_eq!(events[closed_index].payload["tool"], "task.expired");
    let expired = &events[expired_index];
    assert_eq!(expired.payload["state"], "expired");
    assert_eq!(expired.payload["sessions"], MAX_TASK_SESSIONS);
    assert_eq!(expired.payload["session_limit"], MAX_TASK_SESSIONS);
    assert!(
        expired.payload["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("128-session limit")),
        "{}",
        expired.payload
    );
    let started = &events[started_index];
    assert_eq!(started.payload["origin"], "auto");
    assert_eq!(started.payload["session_limit"], MAX_TASK_SESSIONS);
    assert_eq!(started.payload["client_name"], "fleet token");
    assert!(
        started.payload.get("txn").is_none(),
        "task events stay txn-free: {}",
        started.payload
    );
    let lines = audit_lines_of(&config);
    assert!(
        lines.iter().any(|line| {
            line["tool"] == "task.expired"
                && line["event"] == "begin"
                && line["task_id"] == json!(old.id.as_str())
        }),
        "the retirement left a task.expired audit row: {lines:?}"
    );

    // 4. An explicit task at the same cap is not rotated: it refuses with the named limit and
    //    stays running with all its sessions, and `task.status` carries `session_limit`.
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Explicit full task" }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let begun: Value = serde_json::from_str(text_of(&begun)).expect("task.begin answer");
    let explicit_id =
        summrise_core::TaskId::parse(begun["task_id"].as_str().expect("explicit task id"))
            .expect("task id parses");
    let explicit = server.txns().task(&explicit_id).expect("explicit task");
    for index in 0..MAX_TASK_SESSIONS {
        server
            .txns()
            .attach_session(
                &explicit_id,
                &summrise_core::SessionRef::new(format!("fake-explicit-{index}")),
                "terminal",
                "terminal.create",
                &explicit.by,
                now,
            )
            .expect("a fake session attaches to the explicit task");
    }
    let tasks_before = server.txns().tasks().len();
    let refused = raw_call(
        &server,
        "terminal.create",
        json!({ "kind": "pty" }),
        Some(json!({ "task": explicit_id.as_str() })),
        Caller::Owner,
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["code"], "too_many_sessions",
        "{refused}"
    );
    assert_eq!(
        refused["result"]["structuredContent"]["max"], MAX_TASK_SESSIONS,
        "{refused}"
    );
    let refusal_text = refused["result"]["content"][0]["text"]
        .as_str()
        .expect("refusal text");
    assert!(
        refusal_text.contains(&format!("{MAX_TASK_SESSIONS}-session attribution limit")),
        "the refusal names the limit and next action: {refusal_text}"
    );
    let explicit_after = server
        .txns()
        .task(&explicit_id)
        .expect("the explicit task stays retained");
    assert_eq!(explicit_after.state.as_str(), "running");
    assert_eq!(explicit_after.sessions.len(), MAX_TASK_SESSIONS);
    assert_eq!(
        server.txns().tasks().len(),
        tasks_before,
        "a refused explicit call created no fresh auto task"
    );

    let status = raw_call(
        &server,
        "task.status",
        json!({ "task_id": explicit_id.as_str() }),
        None,
        Caller::Owner,
    )
    .await;
    assert_eq!(status["result"]["isError"], false, "{status}");
    let status: Value = serde_json::from_str(text_of(&status)).expect("task.status answer");
    assert_eq!(status["session_limit"], MAX_TASK_SESSIONS, "{status}");
    assert_eq!(
        status["sessions"].as_array().expect("sessions").len(),
        MAX_TASK_SESSIONS,
        "{status}"
    );
}

/// A2/A5 on the local `/mcp` AI door: the optional `X-Summrise-Client-*` headers are recorded in
/// the audit rows (`client_id` plus the sanitized name/version) and become the task's client
/// attribution; the install holder/credential identity stays `install` (the ruled fleet-token
/// scoping only applies to `HolderKind::Token`), and malformed headers never refuse the call —
/// they fall back to today's `initialize.clientInfo` attribution.
#[tokio::test]
async fn local_mcp_client_headers_are_recorded_in_audit_and_malformed_values_are_refused() {
    let device = start("mcp-r1-client-headers").await;
    let mut client = Client::authorized(&device)
        .with_header("X-Summrise-Client-Id", "dsh-local")
        .with_header("X-Summrise-Client-Name", "  DeepSeek\tHarness  ")
        .with_header("X-Summrise-Client-Version", "0.4.0");
    client.initialize().await;

    let begun = client
        .call_raw("task.begin", json!({ "title": "Headered task" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let status = client
        .call_raw("task.status", json!({ "task_id": task_id }))
        .await;
    let status: Value = serde_json::from_str(text_of(&status)).expect("status answer");
    assert_eq!(status["client"]["name"], "DeepSeekHarness", "{status}");
    assert_eq!(status["client"]["version"], "0.4.0", "{status}");

    let lines = audit_lines_of(&device.config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "begin")
        .expect("task.begin begin row");
    assert_eq!(begin["client_id"], "dsh-local", "{begin}");
    assert_eq!(begin["client_name"], "DeepSeekHarness", "{begin}");
    assert_eq!(begin["client_version"], "0.4.0", "{begin}");
    assert_eq!(
        begin["holder_id"], "install",
        "the local /mcp install holder keeps its legacy identity even with a client id: {begin}"
    );
    assert_eq!(begin["holder_kind"], "install", "{begin}");
    let end = lines
        .iter()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "end")
        .expect("task.begin end row");
    assert_eq!(end["client_id"], "dsh-local", "{end}");
    assert_eq!(end["client_name"], "DeepSeekHarness", "{end}");
    assert_eq!(end["client_version"], "0.4.0", "{end}");

    // R3 hard contract: malformed headers no longer fall back. An invalid id and a blank name
    // are refused `client_identity_required` on even `task.list` (identity is required on every
    // tools/call), naming both headers and the configuration next step, before any task work.
    let mut malformed = Client::authorized(&device)
        .with_header("X-Summrise-Client-Id", "not a valid id")
        .with_header("X-Summrise-Client-Name", "   ")
        .with_header("X-Summrise-Client-Version", "1");
    malformed.initialize().await;
    let refused = malformed.call_raw("task.list", json!({})).await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let data = &refused["result"]["structuredContent"];
    assert_eq!(data["code"], "client_identity_required", "{data}");
    assert_eq!(
        data["missing"],
        json!(["X-Summrise-Client-Id", "X-Summrise-Client-Name"]),
        "{data}"
    );
    assert_eq!(data["next"]["action"], "configure_mcp_client", "{data}");
    assert_eq!(data["next"]["reconnect"], true, "{data}");
    let lines = audit_lines_of(&device.config);
    let denied = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "task.list" && line["event"] == "begin")
        .expect("task.list refusal begin row");
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(denied.get("client_id").is_none(), "{denied}");
    assert!(denied.get("client_name").is_none(), "{denied}");
    let denied_end = lines
        .iter()
        .rev()
        .find(|line| line["event"] == "end" && line["id"] == denied["id"])
        .expect("task.list refusal end row");
    assert_eq!(
        denied_end["error_kind"], "client_identity_required",
        "{denied_end}"
    );

    // Only the missing header is named: a valid id with no name names just the name header.
    let mut name_missing = Client::authorized(&device).without_header("X-Summrise-Client-Name");
    name_missing.initialize().await;
    let refused = name_missing.call_raw("task.list", json!({})).await;
    let data = &refused["result"]["structuredContent"];
    assert_eq!(data["code"], "client_identity_required", "{data}");
    assert_eq!(data["missing"], json!(["X-Summrise-Client-Name"]), "{data}");
    assert_eq!(
        data["next"]["headers"],
        json!(["X-Summrise-Client-Name"]),
        "{data}"
    );
}

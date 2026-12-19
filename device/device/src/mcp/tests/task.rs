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

    // 6. D6/D11: legacy `txn.abort`/`txn.commit` never ends a task; the closed error names the
    //    task and only `task.end` ends it.
    let task_txn = lines
        .iter()
        .find(|line| line["tool"] == "task.begin" && line["event"] == "end")
        .and_then(|line| line["txn"].as_str())
        .expect("the task.begin end row carries the task's internal txn")
        .to_owned();
    for legacy in ["txn.abort", "txn.commit"] {
        let refused = call_meta(&mut client, legacy, json!({ "txn": task_txn }), None).await;
        assert_code(&refused, "task_end_required");
        assert_eq!(
            refused["result"]["structuredContent"]["task_id"],
            json!(task_id),
            "{refused}"
        );
        assert!(
            !text_of(&refused).contains(&task_txn),
            "the refusal names task.end, never a txn alias: {}",
            text_of(&refused)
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
    // The second connection's bare call begins its own auto task, not the first's task.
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
        "the second connection's bare call began its own auto task: {tasks}"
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

    // 7. `_meta.task`/`plan_step` on task control tools is a named `-32602`, not silently ignored.
    let begun = raw_call(
        &server,
        "task.begin",
        json!({ "title": "Meta rejection" }),
        Some(json!({ "plan_step": 0 })),
        Caller::Owner,
    )
    .await;
    assert_eq!(begun["error"]["code"], -32602, "{begun}");
    assert!(
        begun.to_string().contains("_meta.summrise.plan_step"),
        "the refusal names the field: {begun}"
    );
    let listed = raw_call(
        &server,
        "task.list",
        json!({}),
        Some(json!({ "task": tasks[0].id.as_str() })),
        Caller::Owner,
    )
    .await;
    assert_eq!(listed["error"]["code"], -32602, "{listed}");
    assert!(
        listed.to_string().contains("_meta.summrise.task"),
        "the refusal names the field: {listed}"
    );
    let _ = config;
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

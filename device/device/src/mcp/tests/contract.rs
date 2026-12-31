//! R3 / A7: the v2.2.16 AI hard contract on the two AI doors: required identity headers,
//! `task_required` for work outside a running task, ambient reads without a task, the
//! `task.begin` work badge / `task_title_invalid`, `task.end.outcome`, the short SOP, and the
//! mesh target enforcement (stamped `"contract": true` only).

use super::super::*;
use super::fixture::*;
use super::helpers::*;
use serde_json::json;

/// A fresh client on the real `/mcp` door with the fixture's task automation off: contract tests
/// observe the refusals themselves.
async fn manual_client(device: &Device) -> Client {
    let mut client = Client::authorized(device).with_manual_task();
    client.initialize().await;
    client
}

fn answer_json(message: &Value) -> Value {
    serde_json::from_str(text_of(message)).expect("the tool answer is JSON")
}

async fn task_count(device: &Device) -> usize {
    let mut lister = manual_client(device).await;
    let listed = lister.call_raw("task.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    answer_json(&listed)["tasks"]
        .as_array()
        .expect("tasks array")
        .len()
}

/// Identity is required on every `/mcp` tools/call — `task.*` and ambient reads included —
/// while `initialize` and `tools/list` stay open. Each missing header is named, with the
/// configuration next step; the refusal never reaches a side effect.
#[tokio::test]
async fn identity_is_required_on_every_mcp_tools_call_and_initialize_list_stay_open() {
    let device = start("mcp-r3-identity").await;

    // initialize (with clientInfo) and tools/list stay open without headers.
    let mut anonymous = Client::authorized(&device).without_identity();
    let handshake = anonymous
        .initialize_with_client_info(json!({ "name": "client-info-only", "version": "0.2.0" }))
        .await;
    let instructions = handshake["result"]["instructions"]
        .as_str()
        .expect("initialize carries instructions");
    assert!(
        instructions.contains("task.begin") && instructions.contains("X-Summrise-Client-Id"),
        "the instructions carry the SOP: {instructions}"
    );
    assert!(
        instructions.len() < 1536,
        "SOP length: {}",
        instructions.len()
    );
    let listed = anonymous.request("tools/list", json!({})).await;
    let listed = message_json(listed).await;
    assert!(
        listed["result"]["tools"]
            .as_array()
            .is_some_and(|t| !t.is_empty()),
        "tools/list stays open without identity headers: {listed}"
    );

    // tools/call without headers is refused before any task or side effect.
    for tool in ["task.begin", "state.get"] {
        let refused = anonymous
            .call_raw(tool, json!({ "title": "No identity" }))
            .await;
        assert_eq!(refused["result"]["isError"], true, "{tool}: {refused}");
        let data = &refused["result"]["structuredContent"];
        assert_eq!(data["code"], "client_identity_required", "{tool}: {data}");
        assert_eq!(
            data["missing"],
            json!(["X-Summrise-Client-Id", "X-Summrise-Client-Name"]),
            "{tool}: {data}"
        );
        assert_eq!(data["next"]["action"], "configure_mcp_client", "{data}");
        assert_eq!(data["next"]["reconnect"], true, "{data}");
    }
    assert_eq!(
        task_count(&device).await,
        0,
        "identity refusal creates no task"
    );

    // An invalid id is missing; a valid id with a blank name names only the name.
    let mut bad_id = Client::authorized(&device)
        .with_manual_task()
        .with_header("X-Summrise-Client-Id", "has space")
        .with_header("X-Summrise-Client-Name", "Valid Name");
    bad_id.initialize().await;
    let refused = bad_id.call_raw("task.list", json!({})).await;
    let data = &refused["result"]["structuredContent"];
    assert_eq!(data["code"], "client_identity_required", "{data}");
    assert_eq!(data["missing"], json!(["X-Summrise-Client-Id"]), "{data}");
    assert_eq!(
        data["next"]["headers"],
        json!(["X-Summrise-Client-Id"]),
        "{data}"
    );

    let mut no_name = Client::authorized(&device)
        .with_manual_task()
        .without_header("X-Summrise-Client-Name");
    no_name.initialize().await;
    let refused = no_name.call_raw("task.list", json!({})).await;
    let data = &refused["result"]["structuredContent"];
    assert_eq!(data["code"], "client_identity_required", "{data}");
    assert_eq!(data["missing"], json!(["X-Summrise-Client-Name"]), "{data}");
}

/// The happy path with identity headers: `task.begin` answers the work badge, work runs under
/// the task, `task.status`/`task.list` recover it task-free, and `task.end` closes it.
#[tokio::test]
async fn identity_and_task_begin_end_round_trip_answers_the_work_badge() {
    let device = start("mcp-r3-badge").await;
    let mut client = Client::authorized(&device)
        .with_manual_task()
        .with_header("X-Summrise-Client-Id", "dsh-local")
        .with_header("X-Summrise-Client-Name", "DeepSeek Harness")
        .with_header("X-Summrise-Client-Version", "0.4.0");
    client.initialize().await;

    // `task.begin` / `task.list` / `task.status` are allowed task-free but still need identity.
    let begun = client
        .call_raw(
            "task.begin",
            json!({ "title": "Inspect the device", "plan": ["Read facts", "Write report"] }),
        )
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let badge = answer_json(&begun);
    let task_id = badge["task_id"].as_str().expect("task id").to_owned();
    assert!(task_id.starts_with("task-"), "{badge}");
    assert_eq!(badge["title"], "Inspect the device", "{badge}");
    assert_eq!(badge["state"], "running", "{badge}");
    assert_eq!(badge["origin"], "api", "{badge}");
    assert_eq!(badge["plan"][0]["title"], "Read facts", "{badge}");
    assert_eq!(badge["plan"][1]["title"], "Write report", "{badge}");
    assert_eq!(badge["client"]["name"], "DeepSeek Harness", "{badge}");
    assert_eq!(badge["client"]["version"], "0.4.0", "{badge}");
    assert!(
        badge["started_at_ms"].as_i64().is_some_and(|ms| ms > 0),
        "{badge}"
    );
    assert_eq!(
        badge["idle_timeout_ms"], 1_800_000,
        "the default idle bound is 30 minutes: {badge}"
    );
    assert!(
        badge["idle_expires_at_ms"]
            .as_i64()
            .is_some_and(|ms| ms > 0),
        "{badge}"
    );
    assert_eq!(badge["next"]["end"]["tool"], "task.end", "{badge}");
    assert_eq!(
        badge["next"]["end"]["arguments"]["task_id"], task_id,
        "{badge}"
    );
    assert_eq!(
        badge["next"]["end"]["arguments"]["outcome"], "completed",
        "{badge}"
    );
    let begin_hint = badge["next"]["hint"]
        .as_str()
        .unwrap_or_else(|| panic!("task.begin carries a next hint: {badge}"));
    for fact in [
        "related_records",
        "records.get",
        "automatically save",
        "records.save",
        "task.end's record",
    ] {
        assert!(
            begin_hint.contains(fact),
            "the task.begin hint names {fact:?}: {begin_hint}"
        );
    }

    // Work under the current task (no per-call task_id; explicit task also works).
    let written = client
        .call_raw(
            "files.write",
            json!({ "path": "report.txt", "content": "done\n" }),
        )
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");
    assert!(device.config.files_root.join("report.txt").exists());

    // `task.status`/`task.list` are allowed task-free and read the running task.
    let status = client
        .call_raw("task.status", json!({ "task_id": task_id }))
        .await;
    assert_eq!(status["result"]["isError"], false, "{status}");
    let status = answer_json(&status);
    assert_eq!(status["client"]["name"], "DeepSeek Harness", "{status}");
    let listed = client.call_raw("task.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    assert_eq!(answer_json(&listed)["tasks"][0]["task_id"], task_id);

    // `task.end` closes it with the required outcome and answers the receipt.
    let ended = client
        .call_raw(
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed", "reason": "report written" }),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    let receipt = answer_json(&ended);
    assert_eq!(receipt["task_id"], task_id, "{receipt}");
    assert_eq!(receipt["state"], "completed", "{receipt}");
    assert!(
        receipt["calls"].as_u64().is_some_and(|calls| calls >= 1),
        "the work call is counted on the receipt: {receipt}"
    );
    assert_eq!(receipt["reason"], "report written", "{receipt}");

    // An ended task's explicit binding is `task_ended` (never a fresh auto task).
    let after = client
        .request(
            "tools/call",
            json!({
                "name": "files.write",
                "arguments": { "path": "after.txt", "content": "x" },
                "_meta": { "summrise": { "task": task_id } }
            }),
        )
        .await;
    let after = message_json(after).await;
    assert_eq!(after["result"]["isError"], true, "{after}");
    assert_eq!(
        after["result"]["structuredContent"]["code"], "task_ended",
        "{after}"
    );
    assert!(!device.config.files_root.join("after.txt").exists());
}

/// A non-ambient call with no running task is refused `task_required` before any side effect,
/// with the executable `task.begin` next step; no auto task is created. `task.begin` itself is
/// allowed task-free (with identity).
#[tokio::test]
async fn task_required_is_refused_before_side_effects_and_names_the_next_step() {
    let device = start("mcp-r3-task-required").await;
    let mut client = manual_client(&device).await;

    let refused = client
        .call_raw("files.write", json!({ "path": "nope.txt", "content": "x" }))
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let data = &refused["result"]["structuredContent"];
    assert_eq!(data["code"], "task_required", "{data}");
    assert_eq!(data["next"]["tool"], "task.begin", "{data}");
    assert_eq!(data["next"]["arguments"]["title"], "...", "{data}");
    let sentence = text_of(&refused);
    assert_eq!(
        sentence, "This call needs a running task. Call task.begin({title: \"...\"}) and retry.",
        "{sentence}"
    );
    assert!(
        !device.config.files_root.join("nope.txt").exists(),
        "task_required ran no side effect"
    );
    assert_eq!(task_count(&device).await, 0, "no auto task is created");

    let lines = audit_lines_of(&device.config);
    let begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "files.write" && line["event"] == "begin")
        .expect("the refusal begin row");
    assert_eq!(begin["decision"], "deny", "{begin}");
    assert!(begin.get("task_id").is_none(), "{begin}");
    let end = lines
        .iter()
        .rev()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the refusal end row");
    assert_eq!(end["error_kind"], "task_required", "{end}");
    assert_eq!(end["client_id"], "test-client", "{end}");

    // Identity present: `task.begin` is allowed task-free, and the retry runs under the task.
    let begun = client
        .call_raw("task.begin", json!({ "title": "Write the file" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = answer_json(&begun)["task_id"]
        .as_str()
        .expect("id")
        .to_owned();
    let written = client
        .call_raw("files.write", json!({ "path": "nope.txt", "content": "x" }))
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");
    assert!(device.config.files_root.join("nope.txt").exists());
    let lines = audit_lines_of(&device.config);
    let admitted = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "files.write" && line["event"] == "begin")
        .expect("admitted begin row");
    assert_eq!(admitted["decision"], "allow", "{admitted}");
    assert_eq!(admitted["task_id"], json!(task_id), "{admitted}");
}

/// Ambient session-free reads need identity but no task; a non-ambient call still needs a task,
/// so the whitelist does not leak.
#[tokio::test]
async fn ambient_reads_need_identity_but_no_task() {
    let device = start("mcp-r3-ambient").await;
    let mut client = manual_client(&device).await;

    for (tool, arguments) in [
        ("state.get", json!({})),
        ("host.facts", json!({})),
        ("runs.list", json!({})),
        ("plugins.list", json!({})),
        ("terminal.list", json!({})),
    ] {
        let answer = client.call_raw(tool, arguments).await;
        assert_eq!(answer["result"]["isError"], false, "{tool}: {answer}");
    }
    // `browser.list` is ambient too, but it starts Chrome and fails in an environment without a
    // browser: it must fail at the capability (never `task_required`), with no task on its row.
    let browser = client.call_raw("browser.list", json!({})).await;
    assert_ne!(
        browser["result"]["structuredContent"]["code"], "task_required",
        "browser.list is ambient, not work: {browser}"
    );
    assert_ne!(
        browser["result"]["structuredContent"]["code"], "client_identity_required",
        "browser.list still carries identity: {browser}"
    );
    assert_eq!(
        task_count(&device).await,
        0,
        "ambient reads leave no task behind"
    );
    let lines = audit_lines_of(&device.config);
    for tool in [
        "state.get",
        "host.facts",
        "runs.list",
        "plugins.list",
        "terminal.list",
        "browser.list",
    ] {
        let begin = lines
            .iter()
            .rev()
            .find(|line| line["tool"] == tool && line["event"] == "begin")
            .unwrap_or_else(|| panic!("{tool} begin row"));
        assert!(
            begin.get("task_id").is_none(),
            "{tool}: an ambient read carries no task: {begin}"
        );
        assert!(
            begin.get("txn").is_none() || begin["txn"].is_null(),
            "{tool}: an ambient read carries no transaction: {begin}"
        );
    }

    // The whitelist does not cover work: `terminal.goal` on an unknown session still needs a task,
    // and the refusal is `task_required` before the capability can answer `unknown_session`.
    let refused = client
        .call_raw(
            "terminal.goal",
            json!({ "id": "session-999999", "action": "set", "goal": "x" }),
        )
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["code"], "task_required",
        "{refused}"
    );
}

/// `task.begin.title` is required and validated: missing, null, non-string or out-of-bounds is
/// `-32602` with `task_title_invalid` in `error.data`, never echoing the value, and no task is
/// created.
#[tokio::test]
async fn task_begin_title_is_required_and_validated_with_stable_code() {
    let too_long = "x".repeat(201);
    // Refusal storm control budgets 5 refusals per (holder, tool) per minute, so split the cases
    // over two fresh devices (4 invalid + valid, then 3 invalid + valid).
    for (label_extra, cases) in [
        (
            "mcp-r3-title-a",
            vec![
                ("missing", None),
                ("null", Some(json!(null))),
                ("number", Some(json!(42))),
                ("empty", Some(json!("   "))),
            ],
        ),
        (
            "mcp-r3-title-b",
            vec![
                ("too long", Some(json!(too_long))),
                ("multiline", Some(json!("one\ntwo"))),
                ("control", Some(json!("a\u{0007}b"))),
            ],
        ),
    ] {
        let device = start(label_extra).await;
        let mut client = manual_client(&device).await;
        for (label, title) in cases {
            let mut arguments = json!({ "plan": ["step"] });
            if let Some(title) = title {
                arguments["title"] = title;
            }
            let refused = client.call_raw("task.begin", arguments).await;
            assert_eq!(
                refused["error"]["code"], -32602,
                "{label}: a bad title is an invalid-params error: {refused}"
            );
            assert_eq!(
                refused["error"]["data"]["code"], "task_title_invalid",
                "{label}: {refused}"
            );
            assert_eq!(
                refused["error"]["data"]["field"], "title",
                "{label}: {refused}"
            );
            let message = refused["error"]["message"].as_str().unwrap_or_default();
            assert!(
                message.contains("task_title_invalid"),
                "{label}: the message names the stable code: {message}"
            );
            assert!(
                !message.contains("xxx") && !message.contains("one\ntwo"),
                "{label}: the value is never echoed: {message:?}"
            );
            assert_eq!(task_count(&device).await, 0, "{label}: no task was created");
        }

        // A valid one-line title with the optional plan runs on the same device.
        let began = client
            .call_raw("task.begin", json!({ "title": "Valid title" }))
            .await;
        assert_eq!(began["result"]["isError"], false, "{began}");
        let badge = answer_json(&began);
        assert_eq!(badge["title"], "Valid title", "{badge}");
        assert!(
            badge["plan"].is_null(),
            "the omitted plan stays absent: {badge}"
        );
    }
}

/// `task.end.outcome` is required and closed; a missing or invalid outcome is `-32602` and never
/// changes the task.
#[tokio::test]
async fn task_end_outcome_is_required_and_leaves_the_task_running() {
    let device = start("mcp-r3-outcome").await;
    let mut client = manual_client(&device).await;
    let begun = client
        .call_raw("task.begin", json!({ "title": "End outcome" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = answer_json(&begun)["task_id"]
        .as_str()
        .expect("id")
        .to_owned();

    let missing = client
        .call_raw("task.end", json!({ "task_id": task_id }))
        .await;
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    assert!(
        missing["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("outcome is required")),
        "{missing}"
    );
    let invalid = client
        .call_raw("task.end", json!({ "task_id": task_id, "outcome": "done" }))
        .await;
    assert_eq!(invalid["error"]["code"], -32602, "{invalid}");
    assert!(
        invalid["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("completed") && message.contains("aborted")),
        "{invalid}"
    );

    let status = client
        .call_raw("task.status", json!({ "task_id": task_id }))
        .await;
    assert_eq!(status["result"]["isError"], false, "{status}");
    assert_eq!(
        answer_json(&status)["state"],
        "running",
        "a bad end changed nothing"
    );

    let ended = client
        .call_raw(
            "task.end",
            json!({ "task_id": task_id, "outcome": "aborted", "reason": "not needed" }),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    assert_eq!(answer_json(&ended)["state"], "aborted");
}

/// Key tool descriptions start with a "when to use" line (the model-facing half of the UX P0).
#[test]
fn key_tool_descriptions_start_with_a_when_to_use_line() {
    for capability in [
        "task", "runs", "terminal", "files", "browser", "state", "journal",
    ] {
        let declared = summrise_core::registry::CAPABILITIES
            .iter()
            .find(|candidate| candidate.name == capability)
            .unwrap_or_else(|| panic!("{capability} capability"));
        for tool in declared.tools {
            let first = tool.description.lines().next().unwrap_or_default();
            assert!(
                first.starts_with("Use when "),
                "{}: first line says when to use it: {first:?}",
                tool.name
            );
            assert!(
                tool.description.contains("\n\n"),
                "{}: the when-to-use line is separate from the description: {:?}",
                tool.name,
                tool.description
            );
        }
    }
    let begin = summrise_core::registry::tool("task.begin").expect("task.begin");
    assert!(
        begin.description.contains("title is required"),
        "{}",
        begin.description
    );
    assert!(
        begin.description.contains("task_title_invalid"),
        "{}",
        begin.description
    );
    let end = summrise_core::registry::tool("task.end").expect("task.end");
    assert!(
        end.description.contains("required outcome"),
        "{}",
        end.description
    );
}

/// The mesh target enforces the hard contract only for a call the gateway stamped with
/// `"contract": true`; an unmarked raw mesh call keeps the retained legacy auto-task path.
#[tokio::test]
async fn mesh_target_enforces_only_a_gateway_contract_stamped_call() {
    let caller_device = "a".repeat(64);
    let holder = format!("token:tok-r3:{caller_device}");
    let scopes = vec![
        "files.*".to_owned(),
        "task.*".to_owned(),
        "state.get".to_owned(),
    ];
    let caller = Caller::Console {
        token_id: &holder,
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let request = |stamp: Option<Value>| {
        let mut request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "files.write", "arguments": { "path": "mesh.txt", "content": "x" } }
        });
        if let Some(stamp) = stamp {
            request["_summrise_gateway_client"] = stamp;
        }
        request
    };

    // 1. Unmarked raw mesh arrival: the legacy/test bridge stays exempt and auto-tasks the call.
    let (server, config, _dir) = console_server("mcp-r3-mesh-legacy");
    let answered = server.handle(&request(None), caller).await;
    assert_eq!(answered["result"]["isError"], false, "{answered}");
    assert!(config.files_root.join("mesh.txt").exists());
    let lines = audit_lines_of(&config);
    let begin = audit_half(&lines, "files.write", "begin");
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert!(
        begin["task_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("task-")),
        "a legacy raw mesh call still auto-tasks: {begin}"
    );

    // 2. Stamped without identity: client_identity_required before the side effect.
    let (server, config, _dir) = console_server("mcp-r3-mesh-identity");
    let answered = server
        .handle(&request(Some(json!({ "contract": true }))), caller)
        .await;
    assert_eq!(answered["result"]["isError"], true, "{answered}");
    assert_eq!(
        answered["result"]["structuredContent"]["code"], "client_identity_required",
        "{answered}"
    );
    assert!(!config.files_root.join("mesh.txt").exists());
    let tasks = server
        .handle(
            &json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "task.list", "arguments": {} }
            }),
            caller,
        )
        .await;
    assert_eq!(tasks["result"]["isError"], false, "{tasks}");
    assert_eq!(
        answer_json(&tasks)["tasks"],
        json!([]),
        "the refusal created no task"
    );

    // 3. Stamped with identity, no task: task_required with the next step.
    let stamp = json!({
        "contract": true, "id": "mesh-client", "name": "Mesh Client", "version": "1.0"
    });
    let (server, config, _dir) = console_server("mcp-r3-mesh-task");
    let answered = server.handle(&request(Some(stamp.clone())), caller).await;
    assert_eq!(answered["result"]["isError"], true, "{answered}");
    assert_eq!(
        answered["result"]["structuredContent"]["code"], "task_required",
        "{answered}"
    );
    assert_eq!(
        answered["result"]["structuredContent"]["next"]["tool"],
        "task.begin"
    );
    assert!(!config.files_root.join("mesh.txt").exists());

    // 4. Stamped with identity: task.begin answers the badge, the work call runs under it, and
    //    the audit rows carry the stamped client id/name/version and the task.
    let begin = server
        .handle(
            &json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "task.begin", "arguments": { "title": "Mesh work" } },
                "_summrise_gateway_client": stamp,
            }),
            caller,
        )
        .await;
    assert_eq!(begin["result"]["isError"], false, "{begin}");
    let badge = answer_json(&begin);
    let task_id = badge["task_id"].as_str().expect("task id").to_owned();
    assert_eq!(badge["client"]["name"], "Mesh Client", "{badge}");
    assert_eq!(badge["title"], "Mesh work", "{badge}");
    let answered = server.handle(&request(Some(stamp)), caller).await;
    assert_eq!(answered["result"]["isError"], false, "{answered}");
    assert!(config.files_root.join("mesh.txt").exists());
    let lines = audit_lines_of(&config);
    let admitted = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "files.write" && line["event"] == "begin")
        .expect("admitted begin row");
    assert_eq!(admitted["decision"], "allow", "{admitted}");
    assert_eq!(admitted["client_id"], "mesh-client", "{admitted}");
    assert_eq!(admitted["client_name"], "Mesh Client", "{admitted}");
    assert_eq!(admitted["client_version"], "1.0", "{admitted}");
    assert_eq!(admitted["task_id"], json!(task_id), "{admitted}");
}

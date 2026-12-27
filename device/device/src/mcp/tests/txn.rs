use super::super::*;
use super::fixture::*;
use super::helpers::*;

/// Assert no task exists on the device, through the real `/mcp` door's `task.list`.
async fn assert_no_tasks(device: &Device) {
    let mut lister = Client::authorized(device).with_manual_task();
    lister.initialize().await;
    let listed = lister.call_raw("task.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let answer: Value = serde_json::from_str(text_of(&listed)).expect("task.list answer");
    assert_eq!(answer["tasks"], json!([]), "no task exists: {answer}");
}

#[tokio::test]
async fn a_goal_round_trips_and_clears_through_the_goal_tool() {
    let (server, _config, _dir) = console_server("mcp-goal-tool");
    let created = tools_call(&server, "terminal.create", json!({ "kind": "pty" })).await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
    let id = created["id"].as_str().expect("a session id").to_owned();

    let set = tools_call(
        &server,
        "terminal.goal",
        json!({ "id": id, "action": "set", "goal": "  ship the spine  " }),
    )
    .await;
    assert_eq!(set["result"]["isError"], false, "{set}");
    let answer: Value = serde_json::from_str(text_of(&set)).expect("goal is JSON");
    assert_eq!(answer["id"], id);
    assert_eq!(
        answer["goal"]["text"], "ship the spine",
        "the answer holds the sentence as stored: {answer}"
    );
    assert_eq!(
        answer["goal"]["by"],
        json!({ "kind": "install", "token_id": null }),
        "the caller that wrote it is its author: {answer}"
    );
    assert!(
        answer["goal"]["at_ms"].as_i64().is_some_and(|at| at > 0),
        "the goal carries when it was written: {answer}"
    );

    let listed = tools_call(&server, "terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert_eq!(
        sessions[0]["goal"]["text"], "ship the spine",
        "the list answers the recorded goal: {sessions}"
    );

    let cleared = tools_call(
        &server,
        "terminal.goal",
        json!({ "id": id, "action": "clear" }),
    )
    .await;
    assert_eq!(cleared["result"]["isError"], false, "{cleared}");
    let answer: Value = serde_json::from_str(text_of(&cleared)).expect("goal is JSON");
    assert!(
        answer["goal"].is_null(),
        "clearing answers absence: {answer}"
    );

    let listed = tools_call(&server, "terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert!(
        sessions[0]["goal"].is_null(),
        "the cleared goal is gone from the list: {sessions}"
    );

    let bad = tools_call(
        &server,
        "terminal.goal",
        json!({ "id": id, "action": "set", "goal": "a\nb" }),
    )
    .await;
    assert_eq!(
        bad["error"]["code"],
        json!(-32602),
        "a goal that is not one sentence is an argument error: {bad}"
    );
    let clear_with_goal = tools_call(
        &server,
        "terminal.goal",
        json!({ "id": id, "action": "clear", "goal": "still here" }),
    )
    .await;
    assert_eq!(
        clear_with_goal["error"]["code"],
        json!(-32602),
        "clear takes no goal: {clear_with_goal}"
    );

    let closed = tools_call(&server, "terminal.close", json!({ "id": id })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}
#[tokio::test]
async fn reaper_audits_idle_abort_with_panel_owner() {
    let dir = TempDir::new("txn-reaper-audit");
    let audit = Arc::new(super::super::Audit::new(&dir.join("data")));
    let txns = Arc::new(crate::txns::TxnRegistry::new("reaper"));
    let txn = txns
        .begin(
            Holder::install(),
            "abandoned work",
            Some(SessionRef::new("session-1")),
            None,
            1,
        )
        .expect("the transaction begins");

    let browser = browser::BrowserRegistry::new(&dir.join("data"), &dir.join("install"));
    super::super::reap_idle(&txns, &audit, &browser, None, 86_400_001).await;

    assert_eq!(
        txns.get(txn.id()).map(|record| record.state()),
        Some(TxnState::Aborted),
        "cleanup happens before the best-effort audit"
    );
    let raw = fs::read_to_string(dir.join("data").join("events.jsonl"))
        .expect("the owner abort audit is on disk");
    let rows: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str(line).expect("each audit row is JSON"))
        .collect();
    assert_eq!(
        rows.len(),
        2,
        "one owner abort has exactly two audit rows: {rows:?}"
    );
    let begin = rows
        .iter()
        .find(|row| row["event"] == "begin" && row["tool"] == "txn.abort")
        .expect("the owner abort has a begin row");
    assert_eq!(begin["decision"], "allow");
    assert_eq!(begin["transport"], "panel");
    assert_eq!(begin["txn"], txn.id().as_str());
    assert_eq!(
        begin["args"],
        "reason=the transaction was idle for 24 hours"
    );
    assert_eq!(begin["ts_ms"], 86_400_001);
    let end = rows
        .iter()
        .find(|row| row["event"] == "end" && row["id"] == begin["id"])
        .expect("the owner abort's end row pairs by id");
    assert_eq!(end["ok"], true);
    assert_eq!(end["outcome"], "aborted");
    assert_eq!(end["transport"], "panel");
    assert_eq!(end["txn"], txn.id().as_str());
    assert_eq!(end["ts_ms"], 86_400_001);
}
/// **EVERY REQUIRED TOOL TELLS A CLIENT IT MAY NAME ITS TRANSACTION.** The gate accepts a `txn`
/// argument and strips it before the capability's parser; a schema that says
/// `additionalProperties: false` and never lists `txn` hides the override from a client that
/// validates its own arguments. The property is optional (inheritance needs no argument) and
/// absent from every exempt tool.
#[test]
fn every_required_tool_advertises_the_transaction_override() {
    for capability in summrise_core::registry::CAPABILITIES {
        for declared in capability.tools {
            let schema = input_schema(declared);
            let property = schema["properties"].get(WORKING_TXN_ARG);
            let policy = summrise_core::registry::txn_policy(declared.name)
                .unwrap_or(summrise_core::TxnPolicy::Required);
            if policy == summrise_core::TxnPolicy::Required {
                assert_eq!(
                    property.and_then(|property| property["type"].as_str()),
                    Some("string"),
                    "{}: a Required tool advertises its txn override",
                    declared.name
                );
                assert!(
                    !schema["required"]
                        .as_array()
                        .is_some_and(|required| required
                            .iter()
                            .any(|name| name == WORKING_TXN_ARG)),
                    "{}: the override is optional, because inheritance needs no argument",
                    declared.name
                );
            } else if let Some(property) = property {
                // `txn.commit`/`txn.abort` have a `txn` argument of their own: the record they
                // end, required on the wire. It is not the gate's override, which an exempt
                // call never rides.
                assert!(
                    schema["required"]
                        .as_array()
                        .is_some_and(|required| required
                            .iter()
                            .any(|name| name == WORKING_TXN_ARG)),
                    "{}: an exempt tool's txn property is its own required argument",
                    declared.name
                );
                assert_eq!(
                    property["type"], "string",
                    "{}: its own txn is a string id",
                    declared.name
                );
            }
        }
    }
}
#[tokio::test]
async fn a_strict_no_argument_plugin_advertises_and_accepts_a_client_session_transaction() {
    let (server, config, dir) = console_server("mcp-plugin-noargs");
    let launcher = crate::plugins::test_support::ScriptedLauncher::new(vec![json!({
        "name": "ready", "description": "Report readiness",
        "inputSchema": { "type": "object", "additionalProperties": false, "title": "No arguments" },
        "annotations": { "readOnlyHint": true, "destructiveHint": false }
    })]);
    let host = crate::plugins::test_support::host(&dir, launcher);
    let source = crate::plugins::test_support::plugin_dir(&dir, "noargs");
    host.add(&source)
        .await
        .expect("the strict no-argument plugin starts");
    let server = server.with_plugins(Arc::new(host));
    let scopes = vec!["*".to_owned()];
    let caller = Caller::Console {
        token_id: "plugin-client",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let discovered = server
        .handle(
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/list"
            }),
            caller,
        )
        .await;
    let tool = discovered["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "noargs.ready")
        .expect("the plugin is discoverable");
    let schema = &tool["inputSchema"];
    assert_eq!(schema["properties"]["txn"]["type"], "string", "{schema}");
    assert_eq!(
        schema["additionalProperties"], false,
        "strictness is preserved"
    );
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["title"], "No arguments");
    assert!(
        schema.get("required").is_none(),
        "txn remains an optional override"
    );
    assert_eq!(
        schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        vec!["txn"]
    );
    let call = |name: &str, arguments: Value| {
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        })
    };
    let created = server
        .handle(&call("terminal.create", json!({"kind": "pty"})), caller)
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).unwrap();
    let begun = server
        .handle(
            &call(
                "txn.begin",
                json!({"session": created["id"], "purpose": "check readiness"}),
            ),
            caller,
        )
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let begun: Value = serde_json::from_str(text_of(&begun)).unwrap();
    let rejected = server
        .handle(
            &call(
                "noargs.ready",
                json!({"txn": begun["txn"], "unexpected": true}),
            ),
            caller,
        )
        .await;
    assert_eq!(
        rejected["result"]["isError"], true,
        "the plugin's strict parser rejects other arguments: {rejected}"
    );
    assert!(text_of(&rejected).contains("this plugin takes no arguments"));
    let reply = server
        .handle(&call("noargs.ready", json!({"txn": begun["txn"]})), caller)
        .await;
    assert_eq!(
        reply["result"]["isError"], false,
        "a schema-valid client call reaches the plugin with txn stripped: {reply}"
    );
    assert_eq!(text_of(&reply), "ready says hi someone");
    let committed = server
        .handle(&call("txn.commit", json!({"txn": begun["txn"]})), caller)
        .await;
    let receipt: Value = serde_json::from_str(text_of(&committed)).unwrap();
    assert_eq!(receipt["observed"]["calls"], 2);
    assert_eq!(receipt["observed"]["failures"], 1);
    assert_eq!(receipt["observed"]["refusals"], 0);
    let lines = audit_lines_of(&config);
    assert!(lines.iter().any(|line| line["tool"] == "noargs.ready"
        && line["decision"] == "allow"
        && line["txn"] == begun["txn"]));
}
#[tokio::test]
async fn a_machine_call_without_a_task_is_refused_on_the_ai_door_and_the_legacy_bridge_still_auto_tasks(
) {
    // A7 hard contract: on the `/mcp` AI door a bare work call with no task is refused
    // `task_required` before any side effect; no ad-hoc auto task is created. The retained raw
    // legacy bridge (`Caller::Owner` in-process, never an HTTP AI door) keeps the old auto-task
    // path, so the legacy code stays exercised.
    let device = start("mcp-gate-required").await;
    let mut client = Client::authorized(&device).with_manual_task();
    client.initialize().await;

    let refused = client
        .call_raw("files.write", json!({ "path": "x", "content": "y" }))
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let data = &refused["result"]["structuredContent"];
    assert_eq!(data["code"], "task_required", "{data}");
    assert_eq!(data["next"]["tool"], "task.begin", "{data}");
    assert_eq!(data["next"]["arguments"]["title"], "...", "{data}");
    assert!(
        !device.config.files_root.join("x").exists(),
        "a call refused task_required ran no side effect"
    );
    let lines = audit_lines(&device);
    let begin = audit_half(&lines, "files.write", "begin");
    assert_eq!(begin["decision"], "deny", "{begin}");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the call has an end line");
    assert_eq!(end["error_kind"], "task_required", "{end}");
    assert_no_tasks(&device).await;

    // The legacy raw bridge still auto-tasks a bare work call.
    let (server, config, _dir) = console_server("mcp-gate-required-raw");
    let ran = legacy_call(
        &server,
        "files.write",
        json!({ "path": "raw.txt", "content": "y" }),
    )
    .await;
    assert_eq!(ran["result"]["isError"], false, "{ran}");
    let lines = audit_lines_of(&config);
    let begin = audit_half(&lines, "files.write", "begin");
    assert_eq!(begin["decision"], "allow", "{begin}");
    let task_id = begin["task_id"]
        .as_str()
        .expect("the legacy raw bridge auto task is on the audit row");
    assert!(task_id.starts_with("task-"), "{begin}");
    assert!(
        begin["txn"]
            .as_str()
            .is_some_and(|txn| txn.starts_with("txn-")),
        "the legacy call rides its auto task's transaction: {begin}"
    );
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the legacy call has an end line");
    assert_eq!(end["ok"], true, "{end}");
    assert_eq!(end["task_id"], json!(task_id), "{end}");
}
#[tokio::test]
async fn a_bootstrap_call_is_audited_with_no_transaction() {
    let device = start("mcp-gate-bootstrap").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // A7: `terminal.create` is work, so the AI door requires a running task first.
    let begun = client
        .call_raw("task.begin", json!({ "title": "bootstrap session" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let created = client
        .call_raw("terminal.create", json!({ "kind": "pty" }))
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");

    let lines = audit_lines(&device);
    let begin = audit_half(&lines, "terminal.create", "begin");
    assert_eq!(begin["decision"], "allow", "{begin}");
    // Under the explicit task the call rides that task's transaction (bootstrap still says why
    // the policy admitted the call).
    assert!(
        begin["txn"]
            .as_str()
            .is_some_and(|txn| txn.starts_with("txn-")),
        "the task's transaction is on the row: {begin}"
    );
    assert_eq!(
        begin["bootstrap"], true,
        "the row says the call is the bootstrap kind: {begin}"
    );
    assert_eq!(
        begin["task_id"],
        json!(task_id),
        "the explicit task is attributed: {begin}"
    );
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the call has an end line");
    assert_eq!(end["ok"], true, "{end}");
}
#[tokio::test]
async fn an_exempt_read_is_audited_with_no_transaction() {
    let device = start("mcp-gate-exempt").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let listed = client.call_raw("terminal.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");

    let lines = audit_lines(&device);
    let begin = audit_half(&lines, "terminal.list", "begin");
    // A6: `terminal.list` is a session-free ambient read, so a bare AI call creates no auto task
    // and rides no transaction (`bootstrap` is still absent); it stays exempt from needing a
    // legacy working transaction.
    assert!(
        begin.get("txn").is_none() || begin["txn"].is_null(),
        "an ambient read carries no transaction: {begin}"
    );
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert!(
        begin.get("bootstrap").is_none(),
        "a read is exempt, not the call that makes a transaction possible: {begin}"
    );
    assert!(
        begin.get("task_id").is_none(),
        "an ambient read leaves no auto task: {begin}"
    );
}
#[tokio::test]
async fn a_call_on_the_transactions_session_inherits_it() {
    let (server, config, _dir) = console_server("mcp-gate-inherit");
    let created = legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await;
    let id = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();

    let begun = legacy_call(
        &server,
        "txn.begin",
        json!({ "session": id, "purpose": "verify the suite" }),
    )
    .await;
    let txn = txn_id_of(&begun);

    let written = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": id, "data": "echo inherited\n" }),
    )
    .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "terminal.write", "end");
    assert_eq!(
        end["txn"],
        json!(txn),
        "the call on the session rides the session's transaction: {end}"
    );
}
/// **THE OPERATOR'S CONSOLE TRANSACTION IS THE MACHINE'S (round 27).** Only the three client
/// credentials — a token, a grant, a mesh peer — are session-bound; the console's operator is the
/// human at the machine's own page, so its session-less transaction still covers a call that
/// names no session.
#[tokio::test]
async fn a_console_operators_session_less_call_rides_its_device_scope_transaction() {
    let (server, config, _dir) = console_server("mcp-gate-device-scope");
    let scopes = vec!["txn.begin".to_owned(), "files.write".to_owned()];
    let caller = Caller::Console {
        token_id: "operator",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };

    let begun = call_as(
        &server,
        caller,
        "txn.begin",
        json!({ "purpose": "write the machine's file" }),
    )
    .await;
    let txn = txn_id_of(&begun);

    let written = call_as(
        &server,
        caller,
        "files.write",
        json!({ "path": "machine.txt", "content": "written on the machine" }),
    )
    .await;

    assert_eq!(written["result"]["isError"], false, "{written}");
    assert_eq!(
        fs::read_to_string(config.files_root.join("machine.txt"))
            .expect("the write reached the files root"),
        "written on the machine"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(
        end["txn"],
        json!(txn),
        "the machine call inherits the caller's device-scope transaction: {end}"
    );
}
/// **A CLIENT'S `txn.begin` WITHOUT A SESSION IS THE CAPABILITY'S OWN REFUSAL (round 27).** The
/// gate does not see this call — `txn.begin` is exempt, or it could not open the record it opens
/// — so the rule has to hold in the capability too: the registry refuses the begin and the tool
/// answers the typed decline, naming the fix rather than a taken slot.
#[tokio::test]
async fn a_clients_begin_without_a_session_is_refused_session_required() {
    let (server, config, _dir) = console_server("mcp-client-begin-no-session");
    let scopes = vec!["txn.begin".to_owned()];
    let caller = Caller::Console {
        token_id: "tok-begins",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };

    let refused = call_as(
        &server,
        caller,
        "txn.begin",
        json!({ "purpose": "work with no session behind it" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let sentence = text_of(&refused);
    assert!(
        sentence.starts_with("txn.begin: session_required: "),
        "the capability names the kind: {sentence:?}"
    );
    for fix in ["terminal.create", "txn.begin {session, purpose}"] {
        assert!(
            sentence.contains(fix),
            "the refusal names the fix {fix:?}: {sentence:?}"
        );
    }
    assert_eq!(
        server.txns().working_count(),
        0,
        "a refused begin mints nothing"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "txn.begin", "end");
    assert_eq!(end["error_kind"], "session_required", "{end}");
    assert!(
        end["txn"].is_null(),
        "no record was minted to carry the refusal: {end}"
    );
}
/// **A CLIENT'S SESSION-BOUND TRANSACTION RIDES A TOOL THAT NAMES NO SESSION.** `files.write`
/// has no `session` argument; the umbrella is the transaction's, so passing its id is the whole
/// contract — and the receipt counts the write against that session's record.
#[tokio::test]
async fn a_clients_session_bound_txn_rides_a_tool_that_names_no_session() {
    let (server, config, _dir) = console_server("mcp-gate-client-session-txn");
    let scopes = vec![
        "terminal.create".to_owned(),
        "txn.begin".to_owned(),
        "txn.commit".to_owned(),
        "files.write".to_owned(),
    ];
    let caller = Caller::Console {
        token_id: "tok-session",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };

    let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": session, "purpose": "write inside the session" }),
        )
        .await,
    );

    let written = call_as(
        &server,
        caller,
        "files.write",
        json!({
            "path": "in-session.txt",
            "content": "kept in the session",
            "txn": txn
        }),
    )
    .await;

    assert_eq!(written["result"]["isError"], false, "{written}");
    assert_eq!(
        fs::read_to_string(config.files_root.join("in-session.txt"))
            .expect("the write reached the files root"),
        "kept in the session"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["txn"], json!(txn), "the write rides the session: {end}");

    let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
    assert_eq!(
        receipt["observed"]["calls"], 1,
        "the write is counted against its transaction: {receipt}"
    );
    assert_eq!(receipt["session"], json!(session), "{receipt}");
}
/// **A CLIENT MAY NOT RIDE A DEVICE-SCOPE RECORD, EVEN A WORKING ONE.** The id exists and the
/// record is open — the refusal is about whose record it is, not whether it exists.
#[tokio::test]
async fn a_client_cannot_ride_a_device_scope_transaction() {
    let (server, config, _dir) = console_server("mcp-gate-client-device-txn");
    let machine = fixture_txn(&server);
    assert!(
        server
            .txns()
            .get(&summrise_core::TxnId::new(&machine))
            .is_some_and(|txn| txn.is_working() && txn.is_device_scope()),
        "the fixture left a working device-scope record"
    );
    let scopes = vec!["files.write".to_owned()];
    let caller = Caller::Console {
        token_id: "tok-rides-machine",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };

    let refused = call_as(
        &server,
        caller,
        "files.write",
        json!({ "path": "ridden.txt", "content": "x", "txn": machine }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("session_required"),
        "the refusal is the session rule, not an unknown id: {}",
        text_of(&refused)
    );
    assert!(
        !config.files_root.join("ridden.txt").exists(),
        "a refused call did not run"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["error_kind"], "session_required", "{end}");
    assert_eq!(
        end["txn"],
        json!(machine),
        "the refusal still names the record the call resolved: {end}"
    );
}
#[tokio::test]
async fn a_session_less_call_without_a_task_is_refused_on_the_ai_door() {
    // A7: a session-less work call is no exception: on `/mcp` it needs a running task and is
    // refused `task_required` before any side effect (no ad-hoc auto task).
    let device = start("mcp-gate-device-required").await;
    let mut client = Client::authorized(&device).with_manual_task();
    client.initialize().await;

    let refused = client
        .call_raw("memory.append", json!({ "text": "no transaction" }))
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["code"], "task_required",
        "{refused}"
    );
    assert_no_tasks(&device).await;

    let begun = client
        .call_raw("task.begin", json!({ "title": "device work" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = serde_json::from_str::<Value>(text_of(&begun)).expect("begin answer")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let ran = client
        .call_raw("memory.append", json!({ "text": "no transaction" }))
        .await;
    assert_eq!(ran["result"]["isError"], false, "{ran}");
    let lines = audit_lines(&device);
    let begin = lines
        .iter()
        .rev()
        .find(|line| line["tool"] == "memory.append" && line["event"] == "begin")
        .expect("the admitted memory.append begin row");
    assert_eq!(begin["task_id"], json!(task_id), "{begin}");
}
/// **BEGINNING ON AN UNKNOWN SESSION SAYS A RESTART RESETS SESSIONS.**
///
/// The `txn.begin` capability's own `unknown_session` decline keeps its code and adds the restart
/// hint and the next action.
#[tokio::test]
async fn beginning_on_an_unknown_session_carries_the_restart_hint() {
    let (server, config, _dir) = console_server("mcp-txn-begin-unknown-session");

    let refused = legacy_call(
        &server,
        "txn.begin",
        json!({ "session": "session-999999", "purpose": "after the restart" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let sentence = text_of(&refused);
    assert!(
        sentence.starts_with("txn.begin: unknown_session: "),
        "the refusal keeps its code: {sentence}"
    );
    assert!(
        sentence.contains("that session is unknown or has been closed"),
        "the refusal still explains the session is gone: {sentence}"
    );
    assert!(
        sentence.contains("if the machine restarted, its sessions were reset"),
        "the refusal explains a restart resets sessions: {sentence}"
    );
    assert!(
        sentence.contains("open a new session with `terminal.create`"),
        "the refusal names the next action: {sentence}"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "txn.begin", "end");
    assert_eq!(
        end["error_kind"], "unknown_session",
        "the audit error kind is unchanged: {end}"
    );
}
#[tokio::test]
async fn a_call_under_an_unknown_transaction_is_refused() {
    // The `txn` argument is legacy internal machinery; the retained raw bridge still refuses an
    // unknown record (`txn_unknown`) and audited the id. AI doors refuse the legacy txn tools and
    // do not rely on this argument (they need a task).
    let (server, config, _dir) = console_server("mcp-gate-unknown");
    let refused = legacy_call(
        &server,
        "files.write",
        json!({ "path": "unknown.txt", "content": "x", "txn": "txn-999" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let sentence = text_of(&refused);
    assert!(
        sentence.starts_with("files.write: txn_unknown: "),
        "the refusal keeps its code and names the id as unknown: {sentence}"
    );
    assert!(
        sentence.contains("if the machine restarted, its transactions were reset"),
        "the refusal explains a restart resets transactions: {sentence}"
    );
    assert!(
        sentence.contains("begin a new transaction"),
        "the refusal names the fix after a restart: {sentence}"
    );
    assert!(
        !config.files_root.join("unknown.txt").exists(),
        "a call refused for its transaction did not run"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["error_kind"], "txn_unknown", "{end}");
    assert_eq!(
        end["txn"],
        json!("txn-999"),
        "the denial carries the id the caller named: {end}"
    );
}
/// **A RESTART RESETS TRANSACTIONS: `txn.commit`/`txn.abort` ON A GONE ID SAY SO TOO.**
///
/// The capability's own `txn_unknown` path (not the gate's) carries the same restart hint; the
/// code and the audit `error_kind` stay `txn_unknown`.
#[tokio::test]
async fn committing_an_unknown_transaction_carries_the_restart_hint() {
    let (server, config, _dir) = console_server("mcp-txn-commit-unknown");

    let refused = legacy_call(
        &server,
        "txn.commit",
        json!({ "txn": "txn-before-the-restart-1" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let sentence = text_of(&refused);
    assert!(
        sentence.starts_with("txn.commit: txn_unknown: "),
        "the refusal keeps its code: {sentence}"
    );
    assert!(
        sentence.contains("if the machine restarted, its transactions were reset"),
        "the refusal explains a restart resets transactions: {sentence}"
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "txn.commit", "end");
    assert_eq!(
        end["error_kind"], "txn_unknown",
        "the audit error kind is unchanged: {end}"
    );
}
#[tokio::test]
async fn a_txn_argument_that_is_not_an_id_is_refused() {
    let device = start("mcp-gate-malformed-txn").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let refused = client
        .call_raw(
            "files.write",
            json!({ "path": "malformed.txt", "content": "x", "txn": 42 }),
        )
        .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("must be a transaction id string"),
        "the refusal names the shape: {}",
        text_of(&refused)
    );
    let lines = audit_lines(&device);
    let begin = audit_half(&lines, "files.write", "begin");
    assert_eq!(begin["decision"], "deny", "{begin}");
    assert!(
        begin["txn"].is_null(),
        "a value that is not an id resolves no transaction: {begin}"
    );
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["error_kind"], "txn_unknown", "{end}");
}
/// **A SESSION'S CALL TAKES ONLY THAT SESSION'S TRANSACTION (the install door here).** Passing a
/// device-scope record to a tool that names a session is `txn_scope_mismatch` for the machine's
/// own door — the shapes disagree. (A *client* never gets this far with a device-scope record:
/// `session_required` refuses it earlier, in `admit_txn`, and round 27's client tests pin that.)
#[tokio::test]
async fn a_session_scoped_call_cannot_use_a_device_scope_transaction() {
    let (server, config, _dir) = console_server("mcp-gate-scope-session");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let machine = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "purpose": "work on the machine" }),
        )
        .await,
    );

    let refused = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": id, "txn": machine, "data": "echo scope\n" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "terminal.write", "end");
    assert_eq!(end["error_kind"], "txn_scope_mismatch", "{end}");
    assert_eq!(end["txn"], json!(machine), "{end}");
}
/// **THE SHAPES STILL DISAGREE FOR THE MACHINE'S OWN DOOR.** A session-bound record passed to a
/// tool that names no session is `txn_scope_mismatch` when the install door sends it. Round 27
/// makes that same pairing the **lawful** client path (`a_clients_session_bound_txn_rides_a_tool
/// _that_names_no_session`): the session is the umbrella, and a client's work is session-bound.
#[tokio::test]
async fn a_device_scope_call_cannot_use_a_session_transaction() {
    let (server, config, _dir) = console_server("mcp-gate-scope-machine");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let session_txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "work on the session" }),
        )
        .await,
    );

    let refused = legacy_call(
        &server,
        "files.write",
        json!({ "path": "wrong.txt", "content": "x", "txn": session_txn }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["error_kind"], "txn_scope_mismatch", "{end}");
    assert_eq!(end["txn"], json!(session_txn), "{end}");
}
#[tokio::test]
async fn a_second_begin_on_the_same_session_is_refused() {
    let (server, config, _dir) = console_server("mcp-gate-second-begin");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let first = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "the first attempt" }),
        )
        .await,
    );

    let second = legacy_call(
        &server,
        "txn.begin",
        json!({ "session": id, "purpose": "the second attempt" }),
    )
    .await;

    assert_eq!(second["result"]["isError"], true, "{second}");
    assert!(
        text_of(&second).contains("already open"),
        "the refusal says one is open: {}",
        text_of(&second)
    );
    let lines = audit_lines_of(&config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "txn.begin" && line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 2, "two begins were attempted: {lines:?}");
    let second_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begins[1]["id"])
        .expect("the second begin has an end line");
    assert_eq!(
        second_end["error_kind"],
        json!("txn_already_open"),
        "the second begin is a typed refusal: {lines:?}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line["event"] == "end" && line["outcome"] == "started")
            .count(),
        1,
        "one begin started a record: {lines:?}"
    );
    assert!(!first.is_empty());
}
#[tokio::test]
async fn a_call_under_an_ended_transaction_is_refused() {
    let (server, config, _dir) = console_server("mcp-gate-ended");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "a finished unit" }),
        )
        .await,
    );
    let committed = legacy_call(&server, "txn.commit", json!({ "txn": txn })).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");

    let refused = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": id, "txn": txn, "data": "echo late\n" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("has ended"),
        "the refusal says it ended: {}",
        text_of(&refused)
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "terminal.write", "end");
    assert_eq!(end["error_kind"], "txn_ended", "{end}");
    assert_eq!(
        end["txn"],
        json!(txn),
        "the denial carries the ended id: {end}"
    );
}
#[tokio::test]
async fn the_receipt_puts_declaration_beside_observation() {
    let (server, _config, _dir) = console_server("mcp-gate-receipt");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let other = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "two writes and a refusal" }),
        )
        .await,
    );

    for data in ["echo one\n", "echo two\n"] {
        let written = legacy_call(
            &server,
            "terminal.write",
            json!({ "id": id, "txn": txn, "data": data }),
        )
        .await;
        assert_eq!(written["result"]["isError"], false, "{written}");
    }
    // A denied call with the txn resolved still counts as a refusal of it: the transaction is
    // named, but it belongs to the other session.
    let denied = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": other, "txn": txn, "data": "not counted as a call\n" }),
    )
    .await;
    assert_eq!(denied["result"]["isError"], true, "{denied}");

    let receipt = json_of(&legacy_call(&server, "txn.commit", json!({ "txn": txn })).await);

    assert_eq!(receipt["txn"], json!(txn), "{receipt}");
    assert_eq!(receipt["state"], "committed", "{receipt}");
    assert_eq!(receipt["session"], json!(id), "{receipt}");
    assert_eq!(receipt["purpose"], "two writes and a refusal", "{receipt}");
    assert_eq!(receipt["by"]["kind"], "install", "{receipt}");
    assert_eq!(
        receipt["observed"]["calls"], 2,
        "only the admitted calls count: {receipt}"
    );
    assert_eq!(receipt["observed"]["failures"], 0, "{receipt}");
    assert_eq!(
        receipt["observed"]["refusals"], 1,
        "the denied call is counted against its transaction: {receipt}"
    );
    assert!(
        receipt["observed"]["duration_ms"].as_u64().is_some(),
        "the receipt names how long it ran: {receipt}"
    );
    assert!(
        receipt["started_at_ms"].as_i64().is_some() && receipt["ended_at_ms"].as_i64().is_some(),
        "the receipt names both ends: {receipt}"
    );
}
#[tokio::test]
async fn a_denied_call_still_counts_against_its_transaction() {
    let (server, config, _dir) = console_server("mcp-gate-denied-counts");
    let scopes = vec!["txn.begin".to_owned(), "txn.commit".to_owned()];
    let caller = Caller::Console {
        token_id: "tok-denied",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    // The token is a client credential, so its transaction is session-bound (round 27). The
    // session is created directly on the registry: this test is about the denial, and the
    // create's own audit pair would be noise.
    let session = server
        .terminal_registry()
        .create(
            summrise_core::Holder {
                kind: summrise_core::HolderKind::Token,
                token_id: Some("tok-denied".to_owned()),
            },
            None,
            terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the token's session");
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": session.as_str(), "purpose": "a scope this token does not have" }),
        )
        .await,
    );

    // Authorize refuses the call (the token does not cover files.write) before dispatch. The
    // gate resolved the transaction the call names first, so the denial carries it and counts
    // — a client's session transaction is passed on calls that name no session (round 27).
    let denied = call_as(
        &server,
        caller,
        "files.write",
        json!({ "path": "denied.txt", "content": "x", "txn": txn }),
    )
    .await;
    assert!(denied.get("error").is_some(), "{denied}");
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["error_kind"], "denied", "{end}");
    assert_eq!(end["txn"], json!(txn), "the denial carries the txn: {end}");

    let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
    assert_eq!(
        receipt["observed"]["refusals"], 1,
        "a denied call is not lost from the receipt: {receipt}"
    );
    assert_eq!(receipt["observed"]["calls"], 0, "{receipt}");
}
#[tokio::test]
async fn an_old_shaped_token_begins_works_and_commits() {
    let (server, config, _dir) = console_server("mcp-old-token-control-plane");
    // The record predates `txn.*`: the list names the session it creates and the write it
    // makes, never the control plane. A client's work is session-bound (round 27), so the
    // session comes first; the begin still needs no `txn.begin` row in the list.
    let scopes = vec!["terminal.create".to_owned(), "files.write".to_owned()];
    let caller = Caller::Console {
        token_id: "tok-old",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": session, "purpose": "an old token still groups work" }),
        )
        .await,
    );
    let wrote = call_as(
        &server,
        caller,
        "files.write",
        json!({ "path": "old.txt", "content": "ok", "txn": txn }),
    )
    .await;
    assert_eq!(wrote["result"]["isError"], false, "{wrote}");
    let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
    assert_eq!(receipt["state"], "committed", "{receipt}");
    assert_eq!(
        receipt["observed"]["calls"], 1,
        "the call is in the receipt: {receipt}"
    );
    let lines = audit_lines_of(&config);
    assert_eq!(
        audit_half(&lines, "files.write", "begin")["txn"],
        json!(txn)
    );
}
/// **A NARROW TOKEN IS REFUSED BY ITS SCOPE, NOT BY THE SESSION RULE (round 27).** The token
/// names the session it works in and the one tool it reads; the write it never named is the
/// authorization's refusal (`denied`), which is a different answer from `session_required` and
/// must stay one.
#[tokio::test]
async fn a_token_narrowed_to_one_tool_begins_a_transaction_and_nothing_else() {
    let (server, _config, _dir) = console_server("mcp-narrow-token");
    let scopes = vec![
        "terminal.create".to_owned(),
        "txn.begin".to_owned(),
        "files.read".to_owned(),
    ];
    let caller = Caller::Console {
        token_id: "tok-narrow",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": session, "purpose": "narrow" }),
        )
        .await,
    );
    for (name, args) in [
        ("files.write", json!({"path":"no","content":"x","txn": txn})),
        ("host.facts", json!({})),
    ] {
        let refused = call_as(&server, caller, name, args).await;
        assert!(
            refused.get("error").is_some() || refused["result"]["isError"] == true,
            "{name}: {refused}"
        );
    }
    // The write is outside the token's scope, so the refusal is the authorization's, not the
    // session rule's: the token did bring a session-bound transaction with it.
    let write = call_as(
        &server,
        caller,
        "files.write",
        json!({ "path": "no", "content": "x", "txn": txn }),
    )
    .await;
    let sentence = write["error"]["message"]
        .as_str()
        .or_else(|| write["result"]["content"][0]["text"].as_str())
        .unwrap_or_default();
    assert!(
        sentence.contains("does not cover"),
        "the refusal is the scope's: {sentence}"
    );
    assert!(
        !sentence.contains("session_required"),
        "a scoped refusal is not a session refusal: {sentence}"
    );
    let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
    assert!(
        receipt["observed"]["refusals"].as_u64().unwrap_or(0) >= 1,
        "a refused call is not lost from the receipt: {receipt}"
    );
}
/// **THE CONTROL PLANE IS OPEN TO EVERY DOOR, AND A CLIENT'S BEGIN IS STILL SESSION-BOUND
/// (round 27).** A credential minted before `txn.*` existed never named `txn.begin`, so the
/// allowlist checkpoints still admit the three control-plane verbs — but the session rule is a
/// rule about the work, not a name in a list: a token, a grant and a mesh peer begin inside a
/// session, and the install door and the console's operator may still begin on the machine.
#[tokio::test]
async fn every_door_begins_a_transaction_from_a_credential_that_predates_it() {
    let (server, _config, _dir) = console_server("mcp-every-door-control-plane");
    // The credential a door hands the device, with the one name that would have made the
    // control plane reachable on its own dropped: `txn.begin` is not in this list.
    let tools = vec![
        "terminal.create".to_owned(),
        "terminal.list".to_owned(),
        "terminal.close".to_owned(),
    ];
    let grant = summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: tools.clone(),
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: true,
        nonce: String::new(),
        grant_epoch: 0,
    };
    let console = Caller::Console {
        token_id: "operator",
        scopes: &tools,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let token = Caller::Console {
        token_id: "tok-bound",
        scopes: &tools,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let grant_door = Caller::Granted {
        grant: &grant,
        arrival: Arrival::Loopback,
        peer: None,
        trace: None,
    };
    let mesh = Caller::Granted {
        grant: &grant,
        arrival: Arrival::Mesh,
        peer: None,
        trace: None,
    };
    let doors: [(&str, Caller<'_>); 5] = [
        ("install", Caller::Owner),
        ("console", console),
        ("token", token),
        ("grant", grant_door),
        ("mesh", mesh),
    ];
    for (door, caller) in doors {
        // A `Required` machine call needs the credential to cover it too: `terminal.create`
        // opens the session a client's transaction is begun inside.
        let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
        assert_eq!(created["result"]["isError"], false, "{door}: {created}");
        let session = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let begun = if door == "install" || door == "console" {
            call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "purpose": "a credential that predates the gate" }),
            )
            .await
        } else {
            call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": session, "purpose": "a credential that predates the gate" }),
            )
            .await
        };
        let txn = txn_id_of(&begun);
        assert!(!txn.is_empty(), "{door}: the begin answers an id");
        let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
        assert_eq!(receipt["txn"], json!(txn), "{door}: {receipt}");
        assert_eq!(receipt["state"], "committed", "{door}: {receipt}");
        // The begin and the commit are the record's own exempt calls, and this test ran no
        // work between them, so the receipt observes no counted call.
        assert_eq!(receipt["observed"]["calls"], 0, "{door}: {receipt}");
    }
}
#[tokio::test]
async fn an_abort_reverts_nothing_and_records_its_reason() {
    let (server, config, _dir) = console_server("mcp-gate-abort");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "an attempt" }),
        )
        .await,
    );
    let written = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": id, "txn": txn, "data": "echo not undone\n" }),
    )
    .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let receipt = json_of(
        &legacy_call(
            &server,
            "txn.abort",
            json!({ "txn": txn, "reason": "the build was red" }),
        )
        .await,
    );

    assert_eq!(receipt["state"], "aborted", "{receipt}");
    assert_eq!(receipt["reason"], "the build was red", "{receipt}");
    assert_eq!(
        receipt["observed"]["calls"], 1,
        "an abort reverts nothing: the call stays observed: {receipt}"
    );
    // The session is still live, and the write's effect is still there.
    let listed = json_of(&legacy_call(&server, "terminal.list", json!({})).await);
    assert_eq!(listed[0]["id"], json!(id), "{listed}");

    let refused = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": id, "txn": txn, "data": "echo after\n" }),
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let lines = audit_lines_of(&config);
    let commit_end = audit_half(&lines, "txn.abort", "end");
    assert_eq!(commit_end["outcome"], "aborted", "{commit_end}");
}
#[tokio::test]
async fn a_begin_with_a_goal_writes_the_session_goal_and_snapshots_it() {
    let (server, _config, _dir) = console_server("mcp-gate-begin-goal");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();

    let begun = json_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({
                "session": id,
                "purpose": "ship the spine",
                "goal": "ship the spine this week",
            }),
        )
        .await,
    );
    let txn = begun["txn"].as_str().expect("a txn id").to_owned();
    assert_eq!(
        begun["goal_at_start"]["text"], "ship the spine this week",
        "the begin snapshots the goal it just wrote: {begun}"
    );
    let listed = json_of(&legacy_call(&server, "terminal.list", json!({})).await);
    assert_eq!(
        listed[0]["goal"]["text"], "ship the spine this week",
        "a session-bound begin writes the session's goal: {listed}"
    );

    // The goal did not change, so the receipt does not name one at the end.
    let receipt = json_of(&legacy_call(&server, "txn.commit", json!({ "txn": txn })).await);
    assert_eq!(
        receipt["goal_at_start"]["text"], "ship the spine this week",
        "{receipt}"
    );
    assert!(
        receipt.get("goal_at_end").is_none(),
        "an unchanged goal is not restated: {receipt}"
    );

    // It changed: the receipt names the new goal.
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "rewrite" }),
        )
        .await,
    );
    let set = legacy_call(
        &server,
        "terminal.goal",
        json!({ "id": id, "action": "set", "goal": "rewrite the parser" }),
    )
    .await;
    assert_eq!(set["result"]["isError"], false, "{set}");
    let receipt = json_of(&legacy_call(&server, "txn.commit", json!({ "txn": txn })).await);
    assert_eq!(
        receipt["goal_at_end"]["text"], "rewrite the parser",
        "a changed goal is named at the end: {receipt}"
    );

    // It was cleared: the ending names the absence rather than omitting the field.
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": "clear it" }),
        )
        .await,
    );
    let cleared = legacy_call(
        &server,
        "terminal.goal",
        json!({ "id": id, "action": "clear" }),
    )
    .await;
    assert_eq!(cleared["result"]["isError"], false, "{cleared}");
    let receipt = json_of(&legacy_call(&server, "txn.commit", json!({ "txn": txn })).await);
    assert!(
        receipt.get("goal_at_end").is_some(),
        "a cleared goal differs, so the field is present: {receipt}"
    );
    assert!(
        receipt["goal_at_end"].is_null(),
        "the cleared goal is an explicit absence: {receipt}"
    );
}
#[tokio::test]
async fn a_close_aborts_the_transaction_and_preserves_its_start_goal() {
    let (server, _config, _dir) = console_server("mcp-gate-close-abort");
    server
        .terminal
        .attach_txn_cleanup(Arc::clone(&server.txns), Arc::clone(&server.audit));
    let created = call_as(
        &server,
        Caller::Owner,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await;
    let id = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let begun = call_as(
        &server,
        Caller::Owner,
        "txn.begin",
        json!({
            "session": id,
            "purpose": "work that outlives its shell",
            "goal": "the umbrella stays",
        }),
    )
    .await;
    let txn = txn_id_of(&begun);
    let closed = call_as(
        &server,
        Caller::Owner,
        "terminal.close",
        json!({ "id": id, "txn": txn }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let closed = json_of(&closed);
    assert_eq!(closed["txn_aborted"], txn);

    // The session is gone, so there is no goal to read — but that is not a clear. The aborted
    // record keeps the snapshot the begin took and does not claim the umbrella changed.
    let record = server
        .txns()
        .get(&summrise_core::TxnId::new(&txn))
        .expect("the aborted record is retained");
    assert_eq!(record.state(), TxnState::Aborted);
    assert_eq!(record.reason(), Some("the terminal session closed"));
    assert_eq!(
        record.goal_at_start().map(|goal| goal.text()),
        Some("the umbrella stays"),
        "the aborted record keeps its start snapshot"
    );

    let committed = call_as(&server, Caller::Owner, "txn.commit", json!({ "txn": txn })).await;
    assert_eq!(committed["result"]["isError"], true, "{committed}");
    assert!(
        text_of(&committed).contains("txn_ended"),
        "an already aborted record cannot be committed: {committed}"
    );
}
#[tokio::test]
async fn a_goal_refused_for_the_wrong_writer_is_a_typed_decline() {
    let (server, config, bus, _dir) = journaled_server("mcp-gate-goal-writer");
    let creator_scopes = vec!["terminal.create".to_owned()];
    let creator = Caller::Console {
        token_id: "tok-creator",
        scopes: &creator_scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(
        &server,
        creator,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await;
    let id = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();

    let writer_scopes = vec!["terminal.goal".to_owned()];
    let writer = Caller::Console {
        token_id: "tok-writer",
        scopes: &writer_scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let refused = call_as(
        &server,
        writer,
        "terminal.goal",
        json!({ "id": id, "action": "set", "goal": "not mine" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("written only by the holder that created it"),
        "the refusal says why: {}",
        text_of(&refused)
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "terminal.goal", "end");
    assert_eq!(
        end["error_kind"], "not_goal_writer",
        "the refusal keeps its own kind on the row: {end}"
    );
    let denials: Vec<_> = journal_of(&bus)
        .into_iter()
        .filter(|event| event.kind == "call.denied")
        .collect();
    assert_eq!(
        denials.len(),
        1,
        "the decline is a denied call: {denials:?}"
    );
    assert_eq!(
        denials[0].payload["reason"], "not_goal_writer",
        "the live event carries the same typed reason: {:?}",
        denials[0].payload
    );
}
/// **A TAKEN SLOT NAMES THE RECORD THAT HOLDS IT.** The console's holder is
/// `console·operator` before and after a console restart, so a second device-scope begin is
/// refused; without the open id and its purpose the restarted console could never adopt or end
/// the record it left behind. The structured data is the device's own fact, not a claim.
#[tokio::test]
async fn an_already_open_refusal_names_the_open_transaction() {
    let (server, _config, _dir) = console_server("mcp-already-open-names-the-record");
    let scopes = vec!["*".to_owned()];
    let caller = Caller::Console {
        token_id: "operator",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let first = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "txn.begin",
                    "arguments": { "purpose": "your console on the machine" }
                }
            }),
            caller,
        )
        .await;
    assert_eq!(first["result"]["isError"], json!(false), "{first}");
    let answer: Value = serde_json::from_str(
        first["result"]["content"][0]["text"]
            .as_str()
            .expect("a begin answers text"),
    )
    .expect("the begin answer is JSON");
    let txn = answer["txn"].as_str().expect("the minted id").to_owned();

    let second = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "txn.begin",
                    "arguments": { "purpose": "a second unit of work" }
                }
            }),
            caller,
        )
        .await;

    assert_eq!(
        second["result"]["isError"],
        json!(true),
        "a taken slot is a refusal: {second}"
    );
    let sentence = second["result"]["content"][0]["text"]
        .as_str()
        .expect("the refusal is a sentence");
    assert!(
        sentence.contains("txn_already_open"),
        "the refusal keeps its kind: {second}"
    );
    assert_eq!(
        second["result"]["structuredContent"],
        json!({ "txn": txn, "purpose": "your console on the machine" }),
        "the refusal names the open record and its declared purpose: {second}"
    );
}

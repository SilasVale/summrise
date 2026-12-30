use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[cfg(unix)]
#[tokio::test]
async fn runs_exec_list_and_get_round_trip_through_mcp() {
    let device = start("mcp-runs").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let executed = client
        .call("runs.exec", json!({ "command": "echo", "args": ["hello"] }))
        .await;
    assert!(executed.get("error").is_none(), "{executed}");
    assert_eq!(executed["result"]["isError"], false, "{executed}");
    let result: Value = serde_json::from_str(text_of(&executed)).expect("exec is JSON");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["stdout"], "hello\n");
    assert_eq!(result["timed_out"], false);
    assert_eq!(result["truncated"], false);
    assert_eq!(
        result["history_recorded"], true,
        "a writable device records every completed run"
    );
    let id = result["id"].as_str().expect("the run has an id").to_owned();

    let listed = client.call("runs.list", json!({ "limit": 5 })).await;
    let rows: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    let rows = rows.as_array().expect("the history is an array");
    assert_eq!(rows.len(), 1, "one run is one row");
    assert_eq!(rows[0]["id"], id);
    assert_eq!(rows[0]["command"], "echo");
    assert_eq!(rows[0]["args"], json!(["hello"]));
    assert_eq!(rows[0]["stdout_bytes"], 6);
    assert!(
        rows[0].get("stdout").is_none(),
        "a history row never carries the output body: {}",
        rows[0]
    );

    let got = client.call("runs.get", json!({ "id": id })).await;
    let row: Value = serde_json::from_str(text_of(&got)).expect("get is JSON");
    assert_eq!(row, rows[0], "get returns the row list returned");

    let unknown = client
        .call("runs.get", json!({ "id": "run-unknown" }))
        .await;
    assert_eq!(unknown["result"]["isError"], true, "{unknown}");
    assert!(
        text_of(&unknown).contains("no run has that id"),
        "an unknown id is a tool-level refusal: {unknown}"
    );

    let outside = client
        .call(
            "runs.exec",
            json!({ "command": "touch", "args": ["ran"], "cwd": "../" }),
        )
        .await;
    assert_eq!(outside["result"]["isError"], true, "{outside}");
    assert!(
        text_of(&outside).contains("the working directory"),
        "the refusal names the working directory: {outside}"
    );
}
#[cfg(unix)]
#[tokio::test]
async fn a_run_that_exits_non_zero_is_a_tool_level_failure() {
    let (server, config, bus, _dir) =
        journaled_server("a_run_that_exits_non_zero_is_a_tool_level_failure");
    let scopes: Vec<String> = [
        "terminal.create",
        "terminal.close",
        "runs.exec",
        "runs.get",
        "runs.list",
        "txn.begin",
        "txn.commit",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let caller = Caller::Console {
        token_id: "run-diagnostics",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(
        &server,
        caller,
        "terminal.create",
        json!({"kind":"pty", "shell":"/bin/sh"}),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"].as_str().unwrap().to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({"session":session, "purpose":"inspect failed capture"}),
        )
        .await,
    );
    let failed = call_as(&server, caller, "runs.exec", json!({"command":"sh", "args":["-c", "printf srm_diag_stdout_marker; printf sk-diag_stderr_marker >&2; exit 2"], "timeout_ms":2000, "txn":txn})).await;
    let listed = call_as(&server, caller, "runs.list", json!({"limit":5})).await;
    let closed = call_as(
        &server,
        caller,
        "terminal.close",
        json!({"id":session, "txn":txn}),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let committed = call_as(&server, caller, "txn.commit", json!({"txn":txn})).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let receipt = json_of(&committed);
    assert_eq!(receipt["observed"]["failures"], 1);
    assert_eq!(receipt["observed"]["refusals"], 0);
    assert!(failed.get("error").is_none(), "{failed}");
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(
        failed["result"]["content"].as_array().map(Vec::len),
        Some(1)
    );
    let rows = json_of(&listed);
    assert_eq!(
        rows.as_array().unwrap().len(),
        1,
        "the process ran before payload assertion: {failed}"
    );
    assert_eq!(rows[0]["exit_code"], 2);
    assert_eq!(rows[0]["timed_out"], false);
    let capture = &failed["result"]["structuredContent"];
    assert!(
        capture.is_object(),
        "executed runs retain structured capture: {failed}"
    );
    let keys: Vec<_> = capture
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "duration_ms",
            "exit_code",
            "history_recorded",
            "id",
            "stderr",
            "stdout",
            "timed_out",
            "truncated"
        ]
    );
    assert_eq!(capture["stdout"], "srm_diag_stdout_marker");
    assert_eq!(capture["stderr"], "sk-diag_stderr_marker");
    assert_eq!(capture["exit_code"], 2);
    assert_eq!(capture["timed_out"], false);
    assert_eq!(capture["truncated"], false);
    assert_eq!(capture["history_recorded"], true);
    let id = capture["id"].as_str().unwrap();
    let duration = capture["duration_ms"].as_u64().unwrap();
    assert_eq!(
        text_of(&failed),
        format!("runs.exec: run {id} exited 2 in {duration} ms")
    );
    assert_eq!(rows[0]["id"], capture["id"]);
    assert_eq!(rows[0]["duration_ms"], capture["duration_ms"]);
    assert!(rows[0].get("stdout").is_none() && rows[0].get("stderr").is_none());
    let lines = audit_lines_of(&config);
    assert_eq!(
        audit_half(&lines, "runs.exec", "end")["error_kind"],
        "executed_failure"
    );
    for shared in [
        serde_json::to_string(&lines).unwrap(),
        serde_json::to_string(&journal_of(&bus)).unwrap(),
    ] {
        for private in [
            "srm_diag_stdout_marker",
            "sk-diag_stderr_marker",
            "\"stdout\"",
            "\"stderr\"",
            "structuredContent",
        ] {
            assert!(!shared.contains(private), "capture stays private: {shared}");
        }
    }
}
#[cfg(unix)]
#[tokio::test]
async fn a_run_whose_program_is_missing_is_a_tool_level_failure() {
    let device = start("mcp-runs-missing").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let missing = client
        .call("runs.exec", json!({ "command": "audit5-no-such-program" }))
        .await;
    assert!(
        missing.get("error").is_none(),
        "a failed run is a tool result, not a protocol error: {missing}"
    );
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    assert!(missing["result"].get("structuredContent").is_none());
    assert_eq!(
        missing["result"]["content"].as_array().map(Vec::len),
        Some(1),
        "MCP puts the reason in one text item: {missing}"
    );
    assert_eq!(
        text_of(&missing),
        "runs.exec: program not found",
        "the device's sentence, not the operating system's: {missing}"
    );
}
#[cfg(unix)]
#[tokio::test]
async fn a_run_killed_by_its_timeout_is_a_tool_level_failure() {
    let (server, config, bus, _dir) =
        journaled_server("a_run_killed_by_its_timeout_is_a_tool_level_failure");
    let scopes: Vec<String> = [
        "terminal.create",
        "terminal.close",
        "runs.exec",
        "runs.get",
        "runs.list",
        "txn.begin",
        "txn.commit",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let caller = Caller::Console {
        token_id: "run-diagnostics",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(
        &server,
        caller,
        "terminal.create",
        json!({"kind":"pty", "shell":"/bin/sh"}),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"].as_str().unwrap().to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({"session":session, "purpose":"inspect failed capture"}),
        )
        .await,
    );
    let failed = call_as(&server, caller, "runs.exec", json!({"command":"sh", "args":["-c", "printf timeout_stdout_marker; printf timeout_stderr_marker >&2; sleep 5"], "timeout_ms":2000, "txn":txn})).await;
    let listed = call_as(&server, caller, "runs.list", json!({"limit":5})).await;
    let closed = call_as(
        &server,
        caller,
        "terminal.close",
        json!({"id":session, "txn":txn}),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let committed = call_as(&server, caller, "txn.commit", json!({"txn":txn})).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let receipt = json_of(&committed);
    assert_eq!(receipt["observed"]["failures"], 1);
    assert_eq!(receipt["observed"]["refusals"], 0);
    assert!(failed.get("error").is_none(), "{failed}");
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(
        failed["result"]["content"].as_array().map(Vec::len),
        Some(1)
    );
    let rows = json_of(&listed);
    assert_eq!(
        rows.as_array().unwrap().len(),
        1,
        "the process ran before payload assertion: {failed}"
    );
    assert_eq!(rows[0]["exit_code"], Value::Null);
    assert_eq!(rows[0]["timed_out"], true);
    let capture = &failed["result"]["structuredContent"];
    assert!(
        capture.is_object(),
        "executed runs retain structured capture: {failed}"
    );
    let keys: Vec<_> = capture
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "duration_ms",
            "exit_code",
            "history_recorded",
            "id",
            "stderr",
            "stdout",
            "timed_out",
            "truncated"
        ]
    );
    assert_eq!(capture["stdout"], "timeout_stdout_marker");
    assert_eq!(capture["stderr"], "timeout_stderr_marker");
    assert_eq!(capture["exit_code"], Value::Null);
    assert_eq!(capture["timed_out"], true);
    assert_eq!(capture["truncated"], false);
    assert_eq!(capture["history_recorded"], true);
    let id = capture["id"].as_str().unwrap();
    let duration = capture["duration_ms"].as_u64().unwrap();
    assert_eq!(
        text_of(&failed),
        format!("runs.exec: run {id} timed out after {duration} ms")
    );
    assert_eq!(rows[0]["id"], capture["id"]);
    assert_eq!(rows[0]["duration_ms"], capture["duration_ms"]);
    assert!(rows[0].get("stdout").is_none() && rows[0].get("stderr").is_none());
    let lines = audit_lines_of(&config);
    assert_eq!(
        audit_half(&lines, "runs.exec", "end")["error_kind"],
        "executed_failure"
    );
    for shared in [
        serde_json::to_string(&lines).unwrap(),
        serde_json::to_string(&journal_of(&bus)).unwrap(),
    ] {
        for private in [
            "timeout_stdout_marker",
            "timeout_stderr_marker",
            "\"stdout\"",
            "\"stderr\"",
            "structuredContent",
        ] {
            assert!(!shared.contains(private), "capture stays private: {shared}");
        }
    }
}
#[cfg(unix)]
#[tokio::test]
async fn a_failed_run_keeps_bounded_capture_without_history_through_the_console_handler() {
    let (mut server, config, bus, _dir) = journaled_server("mcp-runs-console-capture");
    server.runs = Arc::new(crate::capabilities::runs::Runs::with_limits(
        &config.data,
        &config.files_root,
        crate::capabilities::runs::Limits {
            stdout_bytes: 8,
            stderr_bytes: 8,
            ..Default::default()
        },
    ));
    fs::create_dir(config.data.join(crate::capabilities::runs::HISTORY_FILE))
        .expect("a directory deterministically prevents history append");
    let scopes = vec![
        "terminal.create".to_owned(),
        "terminal.close".to_owned(),
        "runs.exec".to_owned(),
        "txn.begin".to_owned(),
        "txn.commit".to_owned(),
    ];
    let caller = Caller::Console {
        token_id: "run-diagnostics",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(
        &server,
        caller,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh" }),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let begun = call_as(
        &server,
        caller,
        "txn.begin",
        json!({ "session": session, "purpose": "inspect bounded failed capture" }),
    )
    .await;
    let txn = txn_id_of(&begun);
    let failed = call_as(
        &server,
        caller,
        "runs.exec",
        json!({
            "command": "sh",
            "args": ["-c", "printf 0123456789; printf abcdefghij >&2; exit 2"],
            "txn": txn,
        }),
    )
    .await;
    let closed = call_as(
        &server,
        caller,
        "terminal.close",
        json!({ "id": session, "txn": txn }),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    assert!(failed.get("error").is_none(), "{failed}");
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(
        failed["result"]["content"].as_array().map(Vec::len),
        Some(1)
    );
    let capture = &failed["result"]["structuredContent"];
    assert!(
        capture.is_object(),
        "the Console handler retains capture: {failed}"
    );
    assert_eq!(capture.as_object().unwrap().len(), 8);
    assert_eq!(capture["stdout"], "01234567");
    assert_eq!(capture["stderr"], "abcdefgh");
    assert_eq!(capture["truncated"], true);
    assert_eq!(capture["history_recorded"], false);
    assert_eq!(capture["exit_code"], 2);
    assert_eq!(capture["timed_out"], false);
    let id = capture["id"].as_str().expect("a run id");
    assert!(!id.is_empty());
    let duration = capture["duration_ms"].as_u64().expect("a duration");
    assert_eq!(
        text_of(&failed),
        format!("runs.exec: run {id} exited 2 in {duration} ms")
    );

    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "runs.exec", "end");
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "executed_failure");
    let events = journal_of(&bus);
    let denied = events
        .iter()
        .find(|event| event.kind == "call.denied" && event.payload["tool"] == "runs.exec")
        .expect("the executed failure has an outcome event");
    assert_eq!(denied.payload["reason"], "executed_failure");
    assert_eq!(denied.payload["ok"], false);
    for shared in [
        serde_json::to_string(&lines).unwrap(),
        serde_json::to_string(&events).unwrap(),
    ] {
        for private in [
            "\"stdout\"",
            "\"stderr\"",
            "structuredContent",
            "01234567",
            "abcdefgh",
            "0123456789",
            "abcdefghij",
        ] {
            assert!(
                !shared.contains(private),
                "capture stays out of shared records: {shared}"
            );
        }
    }
    let committed = call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let receipt = json_of(&committed);
    assert_eq!(receipt["observed"]["failures"], 1);
    assert_eq!(receipt["observed"]["refusals"], 0);
}
#[cfg(unix)]
#[tokio::test]
async fn a_signal_ended_run_keeps_capture_without_claiming_timeout() {
    let device = start("mcp-runs-signal").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let failed = client.call("runs.exec", json!({"command":"sh", "args":["-c", "printf signal_out; printf signal_err >&2; kill -TERM $$"]})).await;
    assert!(failed.get("error").is_none(), "{failed}");
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(
        failed["result"]["content"].as_array().map(Vec::len),
        Some(1)
    );
    let capture = &failed["result"]["structuredContent"];
    assert_eq!(capture.as_object().map(|v| v.len()), Some(8), "{failed}");
    assert_eq!(capture["stdout"], "signal_out");
    assert_eq!(capture["stderr"], "signal_err");
    assert_eq!(capture["exit_code"], Value::Null);
    assert_eq!(capture["timed_out"], false);
    assert_eq!(capture["truncated"], false);
    assert_eq!(capture["history_recorded"], true);
    let listed = client.call("runs.list", json!({"limit":5})).await;
    let rows = json_of(&listed);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["id"], capture["id"]);
    assert_eq!(rows[0]["duration_ms"], capture["duration_ms"]);
    assert_eq!(rows[0]["exit_code"], Value::Null);
    assert_eq!(rows[0]["timed_out"], false);
}
#[cfg(unix)]
#[tokio::test]
async fn r27_run_not_started_has_no_capture_and_reports_not_started() {
    let (server, config, bus, _dir) = journaled_server("mcp-r27-not-started");
    let scopes: Vec<String> = [
        "terminal.create",
        "terminal.close",
        "runs.exec",
        "runs.list",
        "txn.begin",
        "txn.commit",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let caller = Caller::Console {
        token_id: "run-not-started",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(
        &server,
        caller,
        "terminal.create",
        json!({"kind":"pty", "shell":"/bin/sh"}),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"].as_str().unwrap().to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({"session":session, "purpose":"inspect a missing program"}),
        )
        .await,
    );
    let missing = call_as(
        &server,
        caller,
        "runs.exec",
        json!({"command":"r27-no-such-program", "txn":txn}),
    )
    .await;
    let listed = call_as(&server, caller, "runs.list", json!({"limit":5})).await;
    let closed = call_as(
        &server,
        caller,
        "terminal.close",
        json!({"id":session, "txn":txn}),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    assert!(missing.get("error").is_none(), "{missing}");
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    assert_eq!(text_of(&missing), "runs.exec: program not found");
    assert!(missing["result"].get("structuredContent").is_none());
    assert_eq!(json_of(&listed), json!([]));
    assert!(!config.data.join(runs::HISTORY_FILE).exists());
    let lines = audit_lines_of(&config);
    assert_eq!(
        audit_half(&lines, "runs.exec", "end")["error_kind"],
        "run_not_started"
    );
    let events = journal_of(&bus);
    let outcome = events
        .iter()
        .find(|event| event.kind == "call.denied" && event.payload["tool"] == "runs.exec")
        .unwrap();
    assert_eq!(outcome.payload["reason"], "run_not_started");
    let committed = call_as(&server, caller, "txn.commit", json!({"txn":txn})).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let receipt = json_of(&committed);
    assert_eq!(receipt["observed"]["failures"], 1);
    assert_eq!(receipt["observed"]["refusals"], 0);
}
#[cfg(unix)]
#[tokio::test]
async fn a_malformed_run_request_keeps_the_error_envelope() {
    let device = start("mcp-runs-malformed").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let malformed = client.call("runs.exec", json!({ "command": 7 })).await;
    assert!(
        malformed.get("result").is_none(),
        "a malformed request is a protocol error, not a tool result: {malformed}"
    );
    assert_eq!(
        malformed["error"]["code"],
        json!(-32602),
        "invalid params is JSON-RPC's protocol code: {malformed}"
    );
}
#[tokio::test]
async fn a_denied_call_is_call_denied_naming_the_reason_and_no_capability_runs() {
    let (server, _config, bus, _dir) = journaled_server("mcp-call-denied");
    let scopes: Vec<String> = Vec::new();
    let caller = Caller::Console {
        token_id: "tok-1",
        scopes: &scopes,
        allow_destructive: false,
        arrival: Arrival::Mesh,
        trace: None,
    };

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "files.write", "arguments": { "path": "x", "content": "y" } }
            }),
            caller,
        )
        .await;
    assert!(
        reply.get("error").is_some(),
        "the denial crosses as a JSON-RPC error: {reply}"
    );

    let calls: Vec<_> = journal_of(&bus)
        .into_iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect();
    assert_eq!(
        calls
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["call.started", "call.denied"],
        "a denied call is still a pair: {calls:?}"
    );
    assert_eq!(calls[1].payload["reason"], "denied");
    assert_eq!(calls[1].payload["ok"], false);
    assert_eq!(calls[1].payload["door"], "mesh");
    assert_eq!(calls[0].payload["tool"], "files.write");
    assert_eq!(calls[0].payload["door"], "mesh");
    assert_eq!(calls[0].subject, Some(json!({ "token": "tok-1" })));
}
#[tokio::test]
async fn a_granted_destructive_call_asks_before_it_runs() {
    let (server, config, _dir) = console_server("console-ask");
    // The grant must carry its own session/transaction to reach the approval gate (admission
    // precedes approval: a call that cannot be admitted is refused before anyone is asked).
    let grant_holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Mesh,
        token_id: None,
    };
    let session = server
        .terminal_registry()
        .create(
            grant_holder.clone(),
            None,
            terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the grant opens its own session");
    let txn = server
        .txns()
        .begin(
            grant_holder,
            "ask first",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            crate::http::now_ms(),
        )
        .expect("the grant opens its own transaction")
        .id()
        .as_str()
        .to_owned();
    let grant = summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: vec!["files.write".to_owned()],
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: false,
        nonce: String::new(),
        grant_epoch: 0,
    };

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "files.write",
                    "arguments": { "path": "asked.txt", "content": "not yet", "txn": txn }
                }
            }),
            Caller::Granted {
                grant: &grant,
                arrival: Arrival::Mesh,
                peer: None,
                trace: None,
            },
        )
        .await;

    assert_eq!(
        reply["result"]["isError"],
        json!(true),
        "a destructive call without standing consent needs the local page: {reply}"
    );
    assert_eq!(
        reply["result"]["structuredContent"]["code"],
        json!("approval_unavailable"),
        "no page is connected to decide the ask: {reply}"
    );
    assert_eq!(
        reply["result"]["structuredContent"]["cause"],
        json!("page_absent"),
        "{reply}"
    );
    assert!(
        !config.files_root.join("asked.txt").exists(),
        "a call that needs approval must not touch the filesystem"
    );
    let lines = fs::read_to_string(config.data.join("events.jsonl"))
        .expect("the audit log exists")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
        .collect::<Vec<_>>();
    assert_eq!(lines[0]["decision"], "ask");
    assert_eq!(lines[1]["error_kind"], "approval_unavailable");
    assert_eq!(
        lines[1]["result"], "refused",
        "the approval refusal is audited as refused: {lines:?}"
    );
}
#[tokio::test]
async fn a_grant_that_consents_runs_the_destructive_call() {
    let (server, config, _dir) = console_server("console-destructive-allow");
    // O9: a holder may only ride its own transaction. The grant opens its own session and
    // transaction (as a real grant client does) instead of riding an install-owned fixture.
    let grant_holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Mesh,
        token_id: None,
    };
    let session = server
        .terminal_registry()
        .create(
            grant_holder.clone(),
            None,
            terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the grant opens its own session");
    let txn = server
        .txns()
        .begin(
            grant_holder,
            "grant work",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            crate::http::now_ms(),
        )
        .expect("the grant opens its own transaction")
        .id()
        .as_str()
        .to_owned();
    let grant = summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: vec!["files.write".to_owned()],
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: true,
        nonce: String::new(),
        grant_epoch: 0,
    };

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "files.write",
                    "arguments": { "path": "consented.txt", "content": "written", "txn": txn }
                }
            }),
            Caller::Granted {
                grant: &grant,
                arrival: Arrival::Mesh,
                peer: None,
                trace: None,
            },
        )
        .await;

    assert_eq!(reply["id"], 6);
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        fs::read_to_string(config.files_root.join("consented.txt"))
            .expect("the consented write reached the files root"),
        "written"
    );
    let lines = fs::read_to_string(config.data.join("events.jsonl"))
        .expect("the audit log exists")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
        .collect::<Vec<_>>();
    assert_eq!(lines[0]["decision"], "allow");
}
#[tokio::test]
async fn a_running_plugins_tools_are_advertised_after_the_built_ins_and_route_a_call() {
    let (server, config, _dir, launcher, _source) = server_with_plugin("mcp-plugin-route").await;

    // The owner direct handle is the install credential; the full profile is what exposes the
    // plugin management built-ins this test inspects (`plugins.list`/`inspect`/`logs`). Plugin
    // tools themselves are advertised after every built-in regardless of profile. The
    // operator-only mutations (`plugins.add`/`remove`/`restart`) are not in any AI profile.
    let planned = server
        .operator()
        .access
        .profiles
        .plan_set("install", crate::operator::access::AiProfile::Full)
        .expect("plan install full");
    server
        .operator()
        .access
        .profiles
        .commit(planned, 1_000)
        .expect("commit install full");
    let reply = server
        .handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Caller::Owner,
        )
        .await;
    let tools = reply["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list answers: {reply}"));
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    // Every advertised built-in: the full profile is core plus management, i.e. the registry
    // minus the eight internal/operator-only tools (`txn.*`, `browser.cast`,
    // `plugins.add`/`remove`/`restart`, `records.manage`).
    let builtin_count =
        crate::operator::access::AI_CORE_TOOLS.len() + crate::operator::access::AI_FULL_TOOLS.len();
    assert_eq!(builtin_count, 68, "core 49 + full 19");
    assert_eq!(
        names.len(),
        builtin_count + 1,
        "the catalogue is the full-profile built-ins plus the running plugin's tools"
    );
    for operator_only in ["plugins.add", "plugins.remove", "plugins.restart"] {
        assert!(
            !names.contains(&operator_only),
            "the full profile does not advertise the operator-only {operator_only}: {names:?}"
        );
    }
    for kept in ["plugins.list", "plugins.inspect", "plugins.logs"] {
        assert!(
            names.contains(&kept),
            "the full profile keeps {kept}: {names:?}"
        );
    }
    assert_eq!(
        names[builtin_count], "hello.greet",
        "plugin tools follow the built-ins: {names:?}"
    );
    let plugin = &tools[builtin_count];
    assert_eq!(plugin["description"], "Say hello to a name.");
    assert_eq!(plugin["title"], "Greet someone");
    assert_eq!(plugin["annotations"]["readOnlyHint"], true);
    assert_eq!(plugin["annotations"]["destructiveHint"], false);
    assert_eq!(plugin["annotations"]["idempotentHint"], true);
    assert_eq!(plugin["annotations"]["openWorldHint"], false);
    assert_eq!(plugin["inputSchema"]["required"], json!(["name"]));
    assert_eq!(
        plugin["inputSchema"]["properties"]["txn"]["type"], "string",
        "a plugin tool is Required and advertises the surface's transaction override"
    );

    let schema = |name: &str| {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is advertised"))["inputSchema"]
            .clone()
    };
    assert_eq!(schema("plugins.inspect")["required"], json!(["path"]));
    assert_eq!(schema("plugins.logs")["required"], json!(["namespace"]));
    assert_eq!(schema("plugins.list")["properties"], json!({}));
    // The page catalogue still carries the mutation schemas (`plugins.add` names the directory,
    // `remove`/`restart` name the namespace); only the AI profile hides them.
    assert_eq!(
        input_schema(summrise_core::registry::tool("plugins.add").expect("declared"))["required"],
        json!(["path"]),
        "adding names the directory"
    );
    for name in ["plugins.remove", "plugins.restart"] {
        assert_eq!(
            input_schema(summrise_core::registry::tool(name).expect("declared"))["required"],
            json!(["namespace"]),
            "{name}"
        );
    }

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "hello.greet", "arguments": { "name": "Bob", "txn": fixture_txn(&server) } }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(text_of(&reply), "greet says hi Bob");
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);

    // The audit names the namespaced tool exactly as the client called it.
    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .find(|line| line["event"] == "begin" && line["tool"] == "hello.greet")
        .unwrap_or_else(|| panic!("the call has a begin line: {lines:?}"));
    assert_eq!(begin["decision"], "allow");
    let id = begin["id"].clone();
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == id)
        .unwrap_or_else(|| panic!("the call has an end line: {lines:?}"));
    assert_eq!(end["ok"], true);

    // A removed plugin's tools leave the same catalogue at once.
    server
        .plugins
        .remove("hello")
        .await
        .expect("the plugin is removed");
    let reply = server
        .handle(
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
            Caller::Owner,
        )
        .await;
    let names: Vec<&str> = reply["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    assert!(
        !names.contains(&"hello.greet"),
        "a stopped plugin advertises nothing: {names:?}"
    );
}

mod capabilities {
    mod runs {
        use super::super::*;
        use summrise_core::capabilities::runs::LIMITATION_SENTENCES;

        #[tokio::test]
        async fn the_runs_exec_description_on_the_wire_carries_the_limit_sentences() {
            let device = start("mcp-runs-limit-wire").await;
            let mut client = Client::authorized(&device);
            client.initialize().await;

            let response = client.request("tools/list", json!({})).await;
            assert_eq!(response.status(), 200);
            let message = message_json(response).await;
            let tools = message["result"]["tools"]
                .as_array()
                .unwrap_or_else(|| panic!("tools/list answers tools: {message}"));
            let exec = tools
                .iter()
                .find(|tool| tool["name"] == "runs.exec")
                .expect("runs.exec is served");
            let description = exec["description"]
                .as_str()
                .expect("runs.exec has a description");

            // The four sentences T2 assigns to the exec description.
            for sentence in [
                LIMITATION_SENTENCES[0],
                LIMITATION_SENTENCES[1],
                LIMITATION_SENTENCES[4],
                LIMITATION_SENTENCES[5],
            ] {
                assert!(
                    description.contains(sentence),
                    "runs.exec wire description is missing: {sentence}"
                );
            }

            assert_eq!(
                exec["annotations"]["destructiveHint"].as_bool(),
                Some(true),
                "runs.exec stays destructive on the wire: {exec}"
            );

            let properties = exec["inputSchema"]["properties"]
                .as_object()
                .expect("the exec schema has properties");
            let mut keys = properties.keys().cloned().collect::<Vec<_>>();
            keys.sort();

            // The declared keys, plus the pre-existing wire-level transaction override
            // that `with_working_txn_arg` injects for Required-policy tools. Nothing else
            // (in particular no limitation key) may appear in the advertised schema.
            let declared = summrise_core::registry::tool("runs.exec")
                .expect("runs.exec is declared")
                .schema
                .expect("runs.exec has a schema")();
            let mut expected = declared["properties"]
                .as_object()
                .expect("the declared schema has properties")
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            if summrise_core::registry::txn_policy("runs.exec")
                == Some(summrise_core::registry::TxnPolicy::Required)
            {
                expected.push(summrise_core::registry::WORKING_TXN_ARG.to_owned());
            }
            expected.sort();
            assert_eq!(
                keys, expected,
                "the disclosure adds no schema property: {exec}"
            );

            let guide = summrise_core::registry::guide();
            assert!(
                guide.contains(LIMITATION_SENTENCES[0]),
                "the guide carries the accepted limitation"
            );
            assert!(
                guide.contains(LIMITATION_SENTENCES[4]),
                "the guide carries the dedupe limitation"
            );
        }
    }
}

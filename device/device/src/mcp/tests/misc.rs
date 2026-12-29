use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[tokio::test]
async fn initialize_negotiates_the_protocol_version() {
    let device = start("mcp-initialize").await;
    let mut client = Client::authorized(&device);

    let message = client.initialize().await;

    assert_eq!(
        message["result"]["protocolVersion"], "2025-06-18",
        "a version this server knows is the version it answers: {message}"
    );
    assert_eq!(message["result"]["serverInfo"]["name"], "summrise-device");
    assert_eq!(
        message["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(
        message["result"]["capabilities"]["tools"].is_object(),
        "the server advertises tools: {message}"
    );
    assert_eq!(
        message["result"]["capabilities"]["tools"]["listChanged"], false,
        "the registry does not change while the process serves"
    );
}
#[tokio::test]
async fn the_shared_root_is_opt_in_and_its_paths_stay_inside_it() {
    let device = start_with_shared("mcp-files-shared").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let written = client
        .call(
            "files.write",
            json!({ "root": "shared", "path": "tmp.txt", "content": "shared bytes" }),
        )
        .await;
    assert!(written.get("error").is_none(), "{written}");
    assert_eq!(written["result"]["isError"], false, "{written}");
    assert_eq!(
        fs::read_to_string(
            device
                .config
                .files_shared_root
                .as_ref()
                .expect("the fixture configured a shared root")
                .join("tmp.txt")
        )
        .expect("the shared file exists"),
        "shared bytes"
    );

    // The workspace is still separate, and a root the operator did not configure is refused.
    let workspace = client.call("files.list", json!({ "path": "" })).await;
    assert!(!text_of(&workspace).contains("tmp.txt"));
    let shared_list = client
        .call("files.list", json!({ "root": "shared", "path": "" }))
        .await;
    let shared_entries: Value =
        serde_json::from_str(text_of(&shared_list)).expect("the shared listing is JSON");
    assert!(
        shared_entries
            .as_array()
            .expect("the default list answer is an array")
            .iter()
            .any(|entry| entry["name"] == "tmp.txt"),
        "{shared_list}"
    );
    let refused = client
        .call(
            "files.write",
            json!({ "root": "elsewhere", "path": "x.txt", "content": "x" }),
        )
        .await;
    assert!(
        refused.get("error").is_some() || refused["result"]["isError"] == json!(true),
        "{refused}"
    );
}
#[tokio::test]
async fn a_file_written_through_mcp_reads_back_through_mcp() {
    let device = start("mcp-files-round-trip").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // The root exists (the process creates it at startup); `notes` does not until mkdir.
    assert!(
        !device.config.files_root.join("notes").exists(),
        "the fixture starts without the directory the client is about to create"
    );
    let made = client.call("files.mkdir", json!({ "path": "notes" })).await;
    assert!(made.get("error").is_none(), "{made}");
    assert_eq!(made["result"]["isError"], false, "{made}");

    let written = client
        .call(
            "files.write",
            json!({ "path": "notes/todo.txt", "content": "buy milk" }),
        )
        .await;
    assert!(written.get("error").is_none(), "{written}");
    assert_eq!(written["result"]["isError"], false, "{written}");

    // Binary in, binary out: the same path, the bytes carried as base64.
    let binary = vec![0u8, 159, 146, 150, 0, 255, 10, 13];
    let encoded = BASE64.encode(&binary);
    let written = client
        .call(
            "files.write",
            json!({ "path": "notes/blob.bin", "content": encoded, "encoding": "base64" }),
        )
        .await;
    assert!(written.get("error").is_none(), "{written}");
    let decoded = client
        .call(
            "files.read",
            json!({ "path": "notes/blob.bin", "encoding": "base64" }),
        )
        .await;
    let returned = BASE64
        .decode(text_of(&decoded))
        .expect("the answer is base64");
    assert_eq!(returned, binary, "the bytes survive the round trip");

    // A text read of binary is refused with the remedy in the message, not silently mangled.
    let refused = client
        .call("files.read", json!({ "path": "notes/blob.bin" }))
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("base64"),
        "the refusal names the encoding to ask for: {}",
        text_of(&refused)
    );

    let read = client
        .call("files.read", json!({ "path": "notes/todo.txt" }))
        .await;
    assert_eq!(text_of(&read), "buy milk");

    let listed = client.call("files.list", json!({ "path": "notes" })).await;
    let entries: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    let todo = entries
        .as_array()
        .expect("list is an array")
        .iter()
        .find(|entry| entry["name"] == "todo.txt")
        .expect("the text file is listed");
    assert_eq!(todo["kind"], "file");
    assert_eq!(todo["len"], 8);
}

#[tokio::test]
async fn files_list_pages_with_offset_and_reports_the_total() {
    let device = start("mcp-files-list-pages").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    for name in ["a.txt", "b.txt", "c.txt"] {
        let written = client
            .call("files.write", json!({ "path": name, "content": name }))
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");
    }

    let page_answer = client
        .call("files.list", json!({ "path": "", "offset": 1 }))
        .await;
    assert_eq!(page_answer["result"]["isError"], false, "{page_answer}");
    let page: Value =
        serde_json::from_str(text_of(&page_answer)).expect("a paged listing is one JSON object");
    assert_eq!(page["offset"], 1);
    assert_eq!(page["total"], 3);
    assert_eq!(page["next_offset"], Value::Null);
    let names: Vec<&str> = page["entries"]
        .as_array()
        .expect("the page carries entries")
        .iter()
        .map(|entry| entry["name"].as_str().expect("each entry names its file"))
        .collect();
    assert_eq!(names, ["b.txt", "c.txt"]);

    let all: Value = serde_json::from_str(text_of(
        &client.call("files.list", json!({ "path": "" })).await,
    ))
    .expect("the default listing is JSON");
    assert_eq!(
        all.as_array()
            .expect("the default list answer is an array")
            .len(),
        3,
        "a call without offset keeps the existing array answer"
    );
}

#[tokio::test]
async fn memory_appended_through_mcp_is_found_by_search() {
    let device = start("mcp-memory-round-trip").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let appended = client
        .call(
            "memory.append",
            json!({ "text": "the device remembers this", "tags": ["arch"] }),
        )
        .await;
    assert!(appended.get("error").is_none(), "{appended}");
    let appended: Value = serde_json::from_str(text_of(&appended)).expect("append is JSON");
    assert_eq!(appended["appended"], true);
    let id = appended["id"]
        .as_str()
        .expect("append answers the id it minted")
        .to_owned();
    assert_eq!(id.len(), 16, "an id is 8 random bytes as hex: {id}");

    let found = client
        .call("memory.search", json!({ "query": "remembers" }))
        .await;
    let entries: Value = serde_json::from_str(text_of(&found)).expect("search is JSON");
    assert_eq!(entries[0]["id"], id, "search names the entry it returns");
    assert_eq!(entries[0]["text"], "the device remembers this");
    assert_eq!(entries[0]["tags"], json!(["arch"]));

    let hits: Vec<String> = fs::read_to_string(device.config.data.join("memory.jsonl"))
        .expect("the append is on disk")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(hits.len(), 1, "append-only: one entry, one line");
}
#[tokio::test]
async fn memory_entries_are_corrected_and_retired_by_id_through_mcp() {
    let device = start("mcp-memory-edit").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let appended = client
        .call(
            "memory.append",
            json!({ "text": "first version", "tags": ["draft"] }),
        )
        .await;
    let appended: Value = serde_json::from_str(text_of(&appended)).expect("append is JSON");
    let id = appended["id"]
        .as_str()
        .expect("append answers the id it minted")
        .to_owned();

    let updated = client
        .call(
            "memory.update",
            json!({ "id": id, "text": "second version", "tags": ["final"] }),
        )
        .await;
    assert!(updated.get("error").is_none(), "{updated}");
    assert_eq!(updated["result"]["isError"], false, "{updated}");
    let updated: Value = serde_json::from_str(text_of(&updated)).expect("update is JSON");
    assert_eq!(
        updated,
        json!({ "id": id, "text": "second version", "tags": ["final"] }),
        "an update answers exactly the entry it wrote, and cannot change its name"
    );

    let old = client
        .call("memory.search", json!({ "query": "first version" }))
        .await;
    let old: Value = serde_json::from_str(text_of(&old)).expect("search is JSON");
    assert!(
        old.as_array().expect("search is an array").is_empty(),
        "the superseded text is not returned: {old}"
    );
    let found = client
        .call("memory.search", json!({ "query": "second version" }))
        .await;
    let found: Value = serde_json::from_str(text_of(&found)).expect("search is JSON");
    assert_eq!(found[0]["id"], id);
    assert_eq!(found[0]["tags"], json!(["final"]));

    let listed = client.call("memory.list", json!({})).await;
    let listed: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert_eq!(listed[0]["id"], id, "list names the entry it returns");
    assert_eq!(listed[0]["text"], "second version");

    let deleted = client.call("memory.delete", json!({ "id": id })).await;
    assert!(deleted.get("error").is_none(), "{deleted}");
    assert_eq!(deleted["result"]["isError"], false, "{deleted}");
    let deleted: Value = serde_json::from_str(text_of(&deleted)).expect("delete is JSON");
    assert_eq!(deleted, json!({ "deleted": true, "id": id }));

    let listed = client.call("memory.list", json!({})).await;
    let listed: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert!(
        listed.as_array().expect("list is an array").is_empty(),
        "a retired entry is gone from every read: {listed}"
    );

    let again = client.call("memory.delete", json!({ "id": id })).await;
    assert_eq!(again["result"]["isError"], true, "{again}");
    assert!(
        text_of(&again).contains(&id),
        "the refusal names the id that is no longer live: {}",
        text_of(&again)
    );
}
#[tokio::test]
async fn an_update_of_an_unknown_id_is_a_tool_error_that_names_it() {
    let device = start("mcp-memory-no-such-entry").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let refused = client
        .call(
            "memory.update",
            json!({ "id": "no-such-id", "text": "nothing", "tags": [] }),
        )
        .await;

    assert!(refused.get("error").is_none(), "the tool ran: {refused}");
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("no-such-id"),
        "a refusal names the id the caller named: {}",
        text_of(&refused)
    );

    let refused = client
        .call("memory.delete", json!({ "id": "also-missing" }))
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("also-missing"),
        "a delete refusal names its id too: {}",
        text_of(&refused)
    );
}
#[tokio::test]
async fn monitor_tools_round_trip_through_mcp() {
    let device = start("mcp-monitor").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let port = listener.local_addr().expect("the bound address").port();

    let added = client
        .call(
            "monitor.add",
            json!({
                "kind": "tcp",
                "host": "127.0.0.1",
                "port": port,
                "interval_ms": monitor::MIN_INTERVAL_MS,
            }),
        )
        .await;
    assert!(added.get("error").is_none(), "{added}");
    let target: Value = serde_json::from_str(text_of(&added)).expect("the target is JSON");
    let id = target["id"]
        .as_str()
        .expect("the target has an id")
        .to_owned();
    assert_eq!(target["kind"], "tcp");

    let probed = client.call("monitor.probe", json!({ "id": id })).await;
    let sample: Value = serde_json::from_str(text_of(&probed)).expect("the sample is JSON");
    assert_eq!(sample["ok"], true, "a listening socket answers: {sample}");
    assert!(
        sample["latency_ms"].as_u64().is_some(),
        "a connection that happened has a latency: {sample}"
    );
    assert!(sample["ts"].as_u64().is_some());

    let listed = client.call("monitor.list", json!({})).await;
    let targets: Value = serde_json::from_str(text_of(&listed)).expect("the list is JSON");
    let rows = targets.as_array().expect("the list is an array");
    assert_eq!(rows.len(), 1, "one watch is one row");
    assert_eq!(rows[0]["id"], id);
    assert_eq!(rows[0]["kind"], "tcp");
    assert_eq!(rows[0]["port"], port);
    assert_eq!(rows[0]["interval_ms"], monitor::MIN_INTERVAL_MS);
    assert_eq!(
        rows[0]["summary"]["up_now"], true,
        "the manual probe is in the target's series: {targets}"
    );

    let status = client.call("monitor.status", json!({ "id": id })).await;
    let summary: Value = serde_json::from_str(text_of(&status)).expect("the summary is JSON");
    assert_eq!(summary, rows[0]["summary"], "status is the list's summary");

    let removed = client.call("monitor.remove", json!({ "id": id })).await;
    let removed: Value = serde_json::from_str(text_of(&removed)).expect("the result is JSON");
    assert_eq!(removed["removed"], true);
    let listed = client.call("monitor.list", json!({})).await;
    let targets: Value = serde_json::from_str(text_of(&listed)).expect("the list is JSON");
    assert!(targets.as_array().expect("an array").is_empty());

    let again = client.call("monitor.remove", json!({ "id": id })).await;
    let again: Value = serde_json::from_str(text_of(&again)).expect("the result is JSON");
    assert_eq!(
        again["removed"], false,
        "removing a watch that is not there is an honest no-op"
    );
    drop(listener);
}
#[cfg(unix)]
#[tokio::test]
async fn pipe_capture_nonzero_keeps_unfinished_capture_and_private_metadata() {
    let (server, config, bus, _dir) = journaled_server("mcp-open-pipe");
    let server = Arc::new(server);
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
        token_id: "pipe-diagnostics",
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
            json!({"session": session, "purpose": "inspect inherited pipe capture"}),
        )
        .await,
    );
    let worker_server = Arc::clone(&server);
    let worker_txn = txn.clone();
    let worker_scopes = scopes.clone();
    let mut pipe = runs::open_pipe_fixture::OpenPipe::start(
        "mcp-pipe-control",
        "srm_pipe_stdout_marker",
        "sk-pipe_stderr_marker",
        3,
        move |request| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(call_as(
                    &worker_server,
                    Caller::Console {
                        token_id: "pipe-diagnostics",
                        scopes: &worker_scopes,
                        allow_destructive: true,
                        arrival: Arrival::Mesh,
                        trace: None,
                    },
                    "runs.exec",
                    json!({
                        "command": request.command, "args": request.args,
                        "env": request.env, "timeout_ms": request.timeout_ms, "txn": worker_txn,
                    }),
                ))
        },
    );
    let ready = pipe.wait_ready();
    let received = pipe.receive();
    let elapsed = pipe.elapsed();
    let live = pipe
        .holder_pid()
        .is_some_and(|pid| !crate::test_support::process_is_dead(pid));
    let request = pipe.request.clone();
    // Snapshot both owned result serialization and persisted history before distinctive late output.
    let before = received
        .as_ref()
        .ok()
        .map(|value| serde_json::to_string(value).unwrap());
    let history_before = fs::read(config.data.join(runs::HISTORY_FILE));
    let cleanup = pipe.cleanup();
    eprintln!("external MCP result: elapsed={elapsed:?} holder_live_before_release={live} cleanup={cleanup:?}");
    assert!(cleanup.is_ok(), "{cleanup:?}");
    ready.expect("SETUP: holder reached its private control read");
    let failed = received.expect("result within the fixture watchdog");
    assert!(
        live,
        "the inherited holder must remain live until result receipt"
    );
    assert!(elapsed < Duration::from_secs(15));
    assert!(failed.get("error").is_none(), "{failed}");
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(
        failed["result"]["content"].as_array().map(Vec::len),
        Some(1)
    );
    let capture = &failed["result"]["structuredContent"];
    assert_eq!(
        capture.as_object().map(|object| object.len()),
        Some(8),
        "{failed}"
    );
    assert_eq!(
        (
            &capture["stdout"],
            &capture["stderr"],
            &capture["truncated"]
        ),
        (
            &json!("srm_pipe_stdout_marker"),
            &json!("sk-pipe_stderr_marker"),
            &json!(true)
        ),
        "public below-cap prefix/flag tuple: {capture}"
    );
    assert_eq!(capture["exit_code"], 3);
    assert_eq!(capture["timed_out"], false);
    assert_eq!(capture["history_recorded"], true);
    let id = capture["id"].as_str().expect("a run id");
    assert!(id.starts_with("run-") && id.len() > 4);
    let duration = capture["duration_ms"].as_u64().expect("a duration");
    assert!(duration < 15_000);
    assert_eq!(
        text_of(&failed),
        format!("runs.exec: run {id} exited 3 in {duration} ms")
    );
    let got = call_as(&server, caller, "runs.get", json!({"id": id})).await;
    let row = json_of(&got);
    let listed = call_as(&server, caller, "runs.list", json!({"limit": 5})).await;
    assert_eq!(json_of(&listed), json!([row]));
    assert_eq!(row["id"], id);
    assert_eq!(row["exit_code"], 3);
    assert_eq!(row["duration_ms"], duration);
    assert_eq!(row["stdout_bytes"], 22);
    assert_eq!(row["stderr_bytes"], 21);
    assert_eq!(row["stdout_preview"], "srm_***");
    assert_eq!(row["stderr_preview"], "sk-***");
    assert_eq!(row["command"], request.command);
    assert_eq!(row["args"], json!(request.args));
    assert_eq!(
        row["cwd"],
        fs::canonicalize(&config.files_root)
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );
    for field in ["env", "stdout", "stderr"] {
        assert!(row.get(field).is_none());
    }
    assert_eq!(
        history_before.unwrap(),
        fs::read(config.data.join(runs::HISTORY_FILE)).unwrap()
    );
    assert_eq!(before.unwrap(), serde_json::to_string(&failed).unwrap());
    let again = call_as(&server, caller, "runs.get", json!({"id": id})).await;
    assert_eq!(json_of(&again), row);
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "runs.exec", "end");
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "executed_failure");
    let events = journal_of(&bus);
    let denied = events
        .iter()
        .find(|event| event.kind == "call.denied" && event.payload["tool"] == "runs.exec")
        .expect("the journal holds the outcome");
    assert_eq!(denied.payload["reason"], "executed_failure");
    assert_eq!(denied.payload["ok"], false);
    for shared in [
        serde_json::to_string(&lines).unwrap(),
        serde_json::to_string(&events).unwrap(),
    ] {
        for private in [
            "srm_pipe_stdout_marker",
            "sk-pipe_stderr_marker",
            "late-owned-stdout",
            "late-owned-stderr",
            "\"stdout\"",
            "\"stderr\"",
            "structuredContent",
        ] {
            assert!(
                !shared.contains(private),
                "capture stays out of shared records: {shared}"
            );
        }
    }
    let closed = call_as(
        &server,
        caller,
        "terminal.close",
        json!({"id":session, "txn":txn}),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let committed = call_as(&server, caller, "txn.commit", json!({"txn": txn})).await;
    assert_eq!(committed["result"]["isError"], false, "{committed}");
    let receipt = json_of(&committed);
    assert_eq!(receipt["observed"]["failures"], 1);
    assert_eq!(receipt["observed"]["refusals"], 0);
}
#[test]
fn a_command_summary_replaces_credentials_and_keeps_the_command() {
    let args = serde_json::json!({
        "command": "curl -H 'Authorization: Bearer srm_abc123456789' https://example.invalid password=hunter2"
    });
    let summary = super::super::summarize_args("runs.exec", args.as_object().expect("object"))
        .expect("a command is summarized");
    assert!(summary.contains("command="), "{summary}");
    assert!(
        summary.contains("***"),
        "credential shapes are replaced: {summary}"
    );
    assert!(
        !summary.contains("srm_abc123456789"),
        "the token is gone: {summary}"
    );
    assert!(
        !summary.contains("hunter2"),
        "the password is gone: {summary}"
    );
    assert!(
        super::super::summarize_args("memory.save", args.as_object().expect("object")).is_none(),
        "only runs.exec and the terminal tools get their arguments into the audit"
    );
    let terminal = serde_json::json!({ "session_id": "session-3", "data": "echo hi\r" });
    assert_eq!(
        super::super::summarize_args("terminal.write", terminal.as_object().expect("object")),
        Some("session=session-3".to_owned())
    );
    // A goal is a claim, not an operation an operator needs replayed: the audit names the
    // session and the action, and never the sentence a client wrote about itself. The action is
    // what tells Task 4's goal divider whether the claim was set or cleared.
    for (action, expected) in [
        ("set", "session=session-3 action=set"),
        ("clear", "session=session-3 action=clear"),
    ] {
        let goal = serde_json::json!({
            "id": "session-3",
            "action": action,
            "goal": "read the operator's private notes"
        });
        assert_eq!(
            super::super::summarize_args("terminal.goal", goal.as_object().expect("object")),
            Some(expected.to_owned()),
            "the summary names the session and the action, never the goal text"
        );
    }
    let clear = serde_json::json!({ "id": "session-3", "action": "clear" });
    assert_eq!(
        super::super::summarize_args("terminal.goal", clear.as_object().expect("object")),
        Some("session=session-3 action=clear".to_owned())
    );
}
/// A write's path is the operation fact ("what changed") the panel's diff control needs; the
/// bytes and the optional root are payload and must never enter the audit.
#[test]
fn files_write_summary_carries_the_relative_path() {
    let args = serde_json::json!({
        "path": "src/app.rs",
        "content": "a secret payload that is never an audit fact",
        "encoding": "utf8",
        "root": "C:\\Users\\alice\\workspace",
    });
    let summary = super::super::summarize_args("files.write", args.as_object().expect("object"))
        .expect("a write's relative path is summarized");
    assert_eq!(summary, "path=src/app.rs");
    for payload in ["secret payload", "utf8", "alice", "workspace"] {
        assert!(
            !summary.contains(payload),
            "only the path is kept: {summary}"
        );
    }
}
#[test]
fn a_host_path_or_absolute_path_is_not_echoed() {
    let oversized = format!("{}.rs", "a".repeat(4_096));
    for raw in [
        "../../etc/passwd",
        "src/../../etc/passwd",
        "/home/x/y",
        "C:\\Users\\alice\\secret.txt",
        "\\\\server\\share\\secret.txt",
        "src/app\n.rs",
        "src\0app.rs",
        "src\tapp.rs",
        "src app.rs",
        oversized.as_str(),
    ] {
        let args = serde_json::json!({ "path": raw, "content": "payload" });
        let summary =
            super::super::summarize_args("files.write", args.as_object().expect("object"));
        assert_eq!(
            summary, None,
            "traversal, host paths, control bytes and oversized names are refused: {raw:?}"
        );
    }
    // A missing or wrongly typed path is not a fact either; nor does the summary invent one.
    for args in [
        serde_json::json!({ "content": "payload" }),
        serde_json::json!({ "path": 7, "content": "payload" }),
    ] {
        assert_eq!(
            super::super::summarize_args("files.write", args.as_object().expect("object")),
            None
        );
    }
    // `.` is normalized away, matching the Files API's echo and the panel's parser.
    let args = serde_json::json!({ "path": "./src/app.rs" });
    assert_eq!(
        super::super::summarize_args("files.write", args.as_object().expect("object")),
        Some("path=src/app.rs".to_owned())
    );
}
/// A name a capability does not declare is not its call to answer: the router leaves it to the
/// plugin path, so a plugin may still own that name.
#[test]
fn an_unknown_tool_falls_through_the_capability_router() {
    assert!(crate::capabilities::owns("files.read"));
    assert!(crate::capabilities::owns("memory.append"));
    assert!(!crate::capabilities::owns("files.nope"));
    assert!(!crate::capabilities::owns("memory.nope"));
    assert!(!crate::capabilities::owns("memory"));
}
/// **A DESCRIPTION THAT STATES A NUMBER IS A PROMISE, AND NOTHING TIED THE NUMBERS TO THE CODE.**
///
/// The registry's `description` is the MCP tool description: it is what a client's model reads
/// before it calls. Several of them state limits — "at most 1000 entries", "at most 16 sessions",
/// "a frame over 8 MiB is refused" — and a limit that drifts from the constant behind it makes
/// the description a lie in the one direction that matters: the model budgets for a number the
/// device does not honour.
///
/// The check is a table of (tool, the text the description must contain, the constant, the text
/// its value must render as). **It reads the CONSTANTS, not a copy of them**, so changing
/// `MAX_SESSIONS` to 32 without touching the sentence fails here instead of in a model's context
/// window.
///
/// MUTATION (run, not asserted): setting `MAX_SESSIONS` to 32 while the sentence still said 16
/// made this fail with `terminal.create: the description must state \`At most 32 sessions\` (the
/// value is 32); it says \`… At most 16 sessions may be live …\``. Restored, green.
#[test]
fn the_limits_a_description_states_are_the_limits_the_code_enforces() {
    use crate::capabilities::browser;
    use crate::capabilities::files;
    use crate::capabilities::memory;
    use crate::capabilities::monitor;
    use crate::capabilities::runs;
    use crate::capabilities::terminal;
    use crate::plugins::logs;

    // (tool, text the description must contain, the value the constant renders as)
    let rows: [(&str, String, &str); 14] = [
        (
            "files.list",
            format!("{} entries", files::MAX_LIST_ENTRIES),
            &format!("{}", files::MAX_LIST_ENTRIES),
        ),
        (
            "memory.export",
            format!("up to {}", human_bytes(memory::MAX_EXPORT_BYTES)),
            &human_bytes(memory::MAX_EXPORT_BYTES),
        ),
        (
            "terminal.create",
            format!("At most {} sessions", terminal::MAX_SESSIONS),
            &format!("{}", terminal::MAX_SESSIONS),
        ),
        (
            "terminal.create",
            format!("retains {}", human_bytes(terminal::BUFFER_BYTES)),
            &human_bytes(terminal::BUFFER_BYTES),
        ),
        (
            "terminal.create",
            format!("idle for {} minutes", terminal::IDLE_TIMEOUT_MS / 60_000),
            &format!("{}", terminal::IDLE_TIMEOUT_MS / 60_000),
        ),
        (
            "terminal.write",
            format!("At most {}", human_bytes(terminal::MAX_INPUT_BYTES)),
            &human_bytes(terminal::MAX_INPUT_BYTES),
        ),
        (
            "terminal.write",
            format!(
                "cannot finish in {} seconds",
                terminal::WRITE_TIMEOUT_MS / 1_000
            ),
            &format!("{}", terminal::WRITE_TIMEOUT_MS / 1_000),
        ),
        (
            "terminal.read",
            format!("newest {}", human_bytes(terminal::BUFFER_BYTES)),
            &human_bytes(terminal::BUFFER_BYTES),
        ),
        (
            "terminal.resize",
            format!("1..={}", terminal::MAX_DIMENSION),
            &format!("{}", terminal::MAX_DIMENSION),
        ),
        (
            "browser.open",
            format!("at most {} tabs", browser::MAX_TABS),
            &format!("{}", browser::MAX_TABS),
        ),
        (
            "browser.eval",
            format!("over {} is refused", human_bytes(browser::EVAL_MAX_BYTES)),
            &human_bytes(browser::EVAL_MAX_BYTES),
        ),
        (
            "monitor.add",
            format!("At most {} targets", monitor::MAX_TARGETS),
            &format!("{}", monitor::MAX_TARGETS),
        ),
        (
            "monitor.add",
            format!("at least {} ms", monitor::MIN_INTERVAL_MS),
            &format!("{}", monitor::MIN_INTERVAL_MS),
        ),
        (
            "runs.exec",
            format!("at most {} variables", runs::MAX_ENV_VARS),
            &format!("{}", runs::MAX_ENV_VARS),
        ),
    ];
    let _ = logs::MAX_LOG_LINES;

    for (tool, needle, rendered) in rows {
        let definition =
            summrise_core::registry::tool(tool).unwrap_or_else(|| panic!("{tool} is declared"));
        assert!(
            definition.description.contains(&needle),
            "{tool}: the description must state `{needle}` (the value is {rendered}); it says \
             `{}`",
            definition.description
        );
    }

    // THE ROWS THAT ARE PLAIN NUMBERS, kept separate because they need no unit conversion.
    let plain: [(&str, String, usize); 5] = [
        (
            "browser.screenshot",
            format!("{} MiB", browser::SCREENSHOT_MAX_BYTES / (1024 * 1024)),
            browser::SCREENSHOT_MAX_BYTES / (1024 * 1024),
        ),
        (
            "browser.cast",
            format!("{} MiB", browser::CAST_MAX_BYTES / (1024 * 1024)),
            browser::CAST_MAX_BYTES / (1024 * 1024),
        ),
        (
            "browser.cast",
            format!("{} s unpolled", browser::CAST_IDLE_MS / 1_000),
            (browser::CAST_IDLE_MS / 1_000) as usize,
        ),
        (
            "runs.list",
            format!("defaults to {}", runs::DEFAULT_LIST_LIMIT),
            runs::DEFAULT_LIST_LIMIT,
        ),
        (
            "plugins.logs",
            format!("at most {}", logs::MAX_LOG_LINES),
            logs::MAX_LOG_LINES,
        ),
    ];
    for (tool, needle, rendered) in plain {
        let definition =
            summrise_core::registry::tool(tool).unwrap_or_else(|| panic!("{tool} is declared"));
        assert!(
            definition.description.contains(&needle),
            "{tool}: the description must state `{needle}` (the value is {rendered}); it says \
             `{}`",
            definition.description
        );
    }
}
#[tokio::test]
async fn the_mcp_route_without_the_install_token_is_401() {
    let device = start("mcp-no-token").await;

    for token in [None, Some("00".repeat(32))] {
        let client = Client::with_token(&device, token.clone());
        let response = client
            .post(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "intruder", "version": "0" }
                }
            }))
            .await;

        assert_eq!(
            response.status(),
            401,
            "no token (or a wrong one: {token:?}) is refused before MCP sees the request"
        );
        let body: Value =
            serde_json::from_str(&response.text().await.expect("the 401 body is readable"))
                .expect("the 401 body is JSON");
        assert_eq!(body, json!({ "error": "unauthorized" }));
    }
}
/// **CONSOLE=None STILL FAILS CLOSED.** The startup arming runs unconditionally, before
/// either spawn: with the console link absent the mesh spawn still follows, so a pin file
/// already on disk must mark the shared pin unreadable here rather than wait for a console
/// `spawn_with_key` else-branch that may never run.
#[test]
fn console_none_mesh_startup_marks_present_pin_unreadable() {
    let (server, config, _dir) = console_server("c25-startup-mark");
    std::fs::write(
        config.data.join(crate::revocations::REVOCATIONS_FILE),
        b"{}",
    )
    .expect("the pin file is present before startup");
    assert!(
        !server.revocations().is_revoked(&"ab".repeat(32)),
        "before the unconditional startup arming, nothing has been marked"
    );
    super::super::service::arm_revocation_pin_from_disk(&server);
    assert!(
        server.revocations().is_revoked(&"ab".repeat(32)),
        "the startup arming marks a present pin file unreadable with no console link"
    );
    assert_eq!(server.revocations().epoch(), None, "nothing was trusted");
}
#[tokio::test]
async fn a_standalone_device_refuses_to_restart_and_never_calls_the_hook() {
    let (server, calls, _dir) = restart_server("mcp-restart-refused", false);

    let reply = host_restart(&server, 7).await;

    // The denial is either a JSON-RPC error or a tool result flagged `isError`; both are
    // refusals, and the point is that the empty scope never reaches the capability.
    let refused = reply.get("error").is_some() || reply["result"]["isError"] == true;
    assert!(refused, "{reply}");
    assert_eq!(
        text_of(&reply),
        "this device was not started by the launcher; restarting it here would not bring it back",
        "the refusal is the device's sentence, shown as the tool's error: {reply}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "a refusal never asks the restart hook"
    );
}
#[tokio::test]
async fn a_supervised_device_calls_the_restart_hook_once_and_answers_restarting() {
    let (server, calls, _dir) = restart_server("mcp-restart-supervised", true);

    let reply = host_restart(&server, 8).await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        serde_json::from_str::<Value>(text_of(&reply)).expect("the answer is JSON"),
        json!({ "restarting": true }),
        "the answer is the fact, not a promise that the device came back: {reply}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the hook is asked exactly once"
    );
}
#[tokio::test]
async fn a_call_from_the_console_keeps_the_trace_the_console_minted() {
    let (server, _config, bus, _dir) = journaled_server("mcp-call-console-trace");

    let reply = console_call_with_trace(&server, "host.facts", json!({}), "console-42").await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");

    let calls: Vec<_> = journal_of(&bus)
        .into_iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    // The console's own audit line names this trace, so a reader joins the two records on it
    // instead of guessing from timestamps.
    assert_eq!(calls[0].trace, Some(json!({ "call": "console-42" })));
    assert_eq!(calls[1].trace, Some(json!({ "call": "console-42" })));
}
#[tokio::test]
async fn an_allowed_call_is_a_started_and_finished_pair_sharing_one_trace() {
    let (server, config, bus, _dir) = journaled_server("mcp-call-pair");

    let reply = tools_call(&server, "host.facts", json!({})).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");

    let calls: Vec<_> = journal_of(&bus)
        .into_iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect();
    assert_eq!(
        calls
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["call.started", "call.finished"],
        "a call is exactly two events: {calls:?}"
    );
    let trace = calls[0].trace.clone().expect("the pair carries a trace");
    let call = trace["call"]
        .as_str()
        .expect("trace.call is a string")
        .to_owned();
    assert!(
        call.starts_with("call-"),
        "the trace names the call: {call}"
    );
    assert_eq!(
        calls[1].trace,
        Some(trace),
        "both halves share one trace.call"
    );
    assert_eq!(calls[1].seq, calls[0].seq + 1, "the pair is adjacent");
    assert_eq!(calls[0].payload["tool"], "host.facts");
    assert_eq!(calls[0].payload["door"], "loopback");
    assert_eq!(calls[0].payload["row_kind"], "call");
    assert_eq!(calls[1].payload["ok"], true);
    assert_eq!(
        calls[1].payload["door"], "loopback",
        "the finished half names the door too: {:?}",
        calls[1].payload
    );
    // The journal's pair and the audit line describe the same call: one id, one row each.
    let audit = audit_lines_of(&config);
    assert_eq!(
        audit[0]["id"],
        call.trim_start_matches("call-").parse::<u64>().unwrap()
    );
}
#[tokio::test]
async fn a_call_the_device_does_not_offer_is_a_denied_pair_naming_unknown_tool() {
    let (server, _config, bus, _dir) = journaled_server("mcp-call-unknown");

    let reply = tools_call(&server, "no.such_tool", json!({})).await;
    assert!(reply.get("error").is_some(), "{reply}");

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
        "an unknown tool is refused before dispatch, and the pair still names why: {calls:?}"
    );
    assert_eq!(calls[1].payload["reason"], "unknown_tool");
    assert_eq!(calls[1].payload["door"], "loopback");
    assert_eq!(calls[1].payload["row_kind"], "call.denied");
}
#[tokio::test]
async fn a_loopback_context_is_still_the_owner_through_the_console_handler() {
    let (server, config, _dir) = console_server("console-owner");
    let txn = fixture_txn(&server);

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "files.write",
                    "arguments": { "path": "owner.txt", "content": "owner", "txn": txn }
                }
            }),
            Caller::Owner,
        )
        .await;

    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        fs::read_to_string(config.files_root.join("owner.txt"))
            .expect("the owner's write reached the files root"),
        "owner"
    );
    let lines = fs::read_to_string(config.data.join("events.jsonl"))
        .expect("the audit log exists")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
        .collect::<Vec<_>>();
    assert_eq!(lines[0]["decision"], "allow");
}
#[tokio::test]
async fn a_console_token_call_records_its_token_id_on_the_allow_line() {
    let (server, config, _dir) = console_server("console-token-allow");
    // A token is a client credential, so its transaction is session-bound (round 27). The file
    // this read names does not exist, which is the capability's own answer — the point is that
    // the call was allowed and the line carries the id of the token that made it.
    let scopes = vec![
        "terminal.create".to_owned(),
        "txn.begin".to_owned(),
        "files.read".to_owned(),
    ];
    let caller = Caller::Console {
        token_id: "tok-9",
        scopes: &scopes,
        // `terminal.create` is destructive, so the token that opens the session consents to
        // it; the read this test is about is not.
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let created = call_as(&server, caller, "terminal.create", pty_create()).await;
    let session = json_of(&created)["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": session, "purpose": "read inside the token's session" }),
        )
        .await,
    );
    let reply = call_as(
        &server,
        caller,
        "files.read",
        json!({ "path": "missing", "txn": txn }),
    )
    .await;
    assert!(
        reply["result"].is_object(),
        "the scoped token reaches the capability: {reply}"
    );
    let lines = audit_lines_of(&config);
    assert_eq!(lines[0]["decision"], "allow", "{lines:?}");
    assert_eq!(lines[0]["token_id"], "tok-9", "{lines:?}");
    assert_eq!(lines[1]["token_id"], "tok-9", "{lines:?}");
}

//! The MCP round-trip: rmcp's own client against the installed app.

use super::*;

/// Drive the installed app's `/mcp` endpoint the way a product client does: rmcp's streamable-HTTP
/// client with the install token as its bearer, one `tools/list` and one Task-API round trip
/// (`task.begin`, `files.mkdir`, `files.write`, `files.read`).
///
/// The fixture deletes nothing and creates no files tree: a fresh data directory is the point. The
/// audit file is asserted from the server's side as eight lines — a begin and an end per call, paired
/// by id — so the write is the record of a call that went through `authorize`, not a test shortcut.
pub(crate) fn mcp_files_round_trip(fixture: &Fixture) {
    let workspace = fixture.data.join("workspace");
    assert!(
        workspace.is_dir(),
        "the app creates its files root at startup, before the first MCP call: {}",
        workspace.display()
    );
    assert!(
        !workspace.join("notes").exists(),
        "a fresh install has no files tree for the client to inherit"
    );

    let config = mcp_client_config(
        format!("http://127.0.0.1:{}/mcp", fixture.port),
        fixture.token.clone(),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build the MCP client's runtime");

    runtime.block_on(async {
        let client = ()
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("rmcp's client completes the MCP handshake with the installed app");

        // `/mcp` with the install token is an AI door: it advertises the default core profile in
        // registry order, not the whole registry — no internal `txn.*`/`browser.cast`, and no
        // full-only management tools.
        let tools = client.list_all_tools().await.expect("tools/list answers");
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        let expected: Vec<&str> = vec![
            "files.read",
            "files.write",
            "files.mkdir",
            "files.list",
            "memory.append",
            "memory.update",
            "memory.delete",
            "memory.search",
            "memory.list",
            "memory.export",
            "records.save",
            "records.update",
            "records.delete",
            "records.restore",
            "records.get",
            "records.search",
            "records.list",
            "loops.start",
            "loops.status",
            "loops.stop",
            "loops.list",
            "terminal.create",
            "terminal.write",
            "terminal.read",
            "terminal.resize",
            "terminal.close",
            "terminal.list",
            "terminal.goal",
            "terminal.screen",
            "browser.list",
            "browser.open",
            "browser.navigate",
            "browser.eval",
            "browser.click",
            "browser.type",
            "browser.screenshot",
            "browser.close",
            "runs.exec",
            "runs.list",
            "runs.get",
            "runs.status",
            "host.facts",
            "screen.capture",
            "state.get",
            "task.begin",
            "task.update",
            "task.end",
            "task.status",
            "task.list",
        ];
        assert_eq!(
            names, expected,
            "the installed app advertises the default core AI profile"
        );

        // Every machine call needs working context: the Task API is the AI client's language. The
        // client begins its task and the following bare calls ride its current task; `txn` is
        // internal machinery and is never named by an AI caller.
        let begun = client
            .call_tool(
                CallToolRequestParams::new("task.begin")
                    .with_arguments(call_arguments(json!({ "title": "the files round trip" }))),
            )
            .await
            .expect("task.begin is answered");
        assert_eq!(begun.is_error, Some(false), "task.begin opened: {begun:?}");
        let begun = tool_json(&begun);
        assert!(
            begun["task_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("task-")),
            "task.begin answers a task id: {begun}"
        );

        let made = client
            .call_tool(
                CallToolRequestParams::new("files.mkdir")
                    .with_arguments(call_arguments(json!({ "path": "notes" }))),
            )
            .await
            .expect("files.mkdir is answered");
        assert_eq!(
            made.is_error,
            Some(false),
            "files.mkdir succeeded: {made:?}"
        );
        assert!(
            workspace.join("notes").is_dir(),
            "the client's mkdir created the directory inside the startup-created root"
        );

        let content = "written through MCP on Windows";
        let written =
            client
                .call_tool(CallToolRequestParams::new("files.write").with_arguments(
                    call_arguments(json!({ "path": "notes/lane.txt", "content": content })),
                ))
                .await
                .expect("files.write is answered");
        assert_eq!(
            written.is_error,
            Some(false),
            "files.write succeeded: {written:?}"
        );

        let read = client
            .call_tool(
                CallToolRequestParams::new("files.read")
                    .with_arguments(call_arguments(json!({ "path": "notes/lane.txt" }))),
            )
            .await
            .expect("files.read is answered");
        assert_eq!(read.is_error, Some(false), "files.read succeeded: {read:?}");
        let read_back = read
            .content
            .iter()
            .find_map(|block| block.as_text())
            .map(|text| text.text.as_str());
        assert_eq!(
            read_back,
            Some(content),
            "the bytes read back are the bytes written"
        );

        client
            .cancel()
            .await
            .expect("the MCP client closes cleanly");
    });

    // Two audit lines per call: the `begin` line is written before the capability runs, the `end`
    // line after it. Four calls (task.begin, mkdir, write, read) leave eight audit lines whose ids
    // pair in call order. The log also carries non-audit lifecycle events (a cancelled session's
    // task detaches and appends `task.detached`), so pair only the audit records.
    let audit = fs::read_to_string(fixture.data.join("events.jsonl"))
        .expect("the MCP calls appended to the audit file");
    let lines: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
        .collect();
    let audit: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "begin" || line["event"] == "end")
        .collect();
    assert_eq!(audit.len(), 8, "four calls, two lines each: {lines:?}");
    for (pair, tool) in
        audit
            .chunks(2)
            .zip(["task.begin", "files.mkdir", "files.write", "files.read"])
    {
        let (begin, end) = (&pair[0], &pair[1]);
        assert_eq!(begin["event"], "begin", "{lines:?}");
        assert_eq!(begin["tool"], tool, "{lines:?}");
        assert_eq!(begin["decision"], "allow", "{lines:?}");
        assert_eq!(end["event"], "end", "{lines:?}");
        assert_eq!(end["ok"], true, "{lines:?}");
        assert_eq!(
            begin["id"], end["id"],
            "the begin and end lines name one call: {lines:?}"
        );
    }
}

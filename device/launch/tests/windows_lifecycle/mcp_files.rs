//! The MCP round-trip: rmcp's own client against the installed app.

use super::*;

/// Drive the installed app's `/mcp` endpoint the way a product client does: rmcp's streamable-HTTP
/// client with the install token as its bearer, one `tools/list`, one `files.mkdir` and one
/// `files.write` + `files.read`.
///
/// The fixture deletes nothing and creates no files tree: a fresh data directory is the point. The
/// audit file is asserted from the server's side as six lines — a begin and an end per call, paired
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

    let config = StreamableHttpClientTransportConfig::with_uri(format!(
        "http://127.0.0.1:{}/mcp",
        fixture.port
    ))
    .auth_header(fixture.token.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build the MCP client's runtime");

    runtime.block_on(async {
        let client = ()
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("rmcp's client completes the MCP handshake with the installed app");

        let tools = client.list_all_tools().await.expect("tools/list answers");
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        let registry: Vec<&str> = summrise_core::registry::CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .map(|tool| tool.name)
            .collect();
        assert_eq!(
            names, registry,
            "the installed app advertises the registry's tools"
        );

        // Every machine call needs a working transaction. The direct `/mcp` door is `install`,
        // which has no device-scope slot, so the client begins one and names it on each call.
        let begun = client
            .call_tool(
                CallToolRequestParams::new("txn.begin")
                    .with_arguments(call_arguments(json!({ "purpose": "the files round trip" }))),
            )
            .await
            .expect("txn.begin is answered");
        assert_eq!(begun.is_error, Some(false), "txn.begin opened: {begun:?}");
        let txn = tool_json(&begun)["txn"]
            .as_str()
            .expect("a txn id")
            .to_owned();

        let made = client
            .call_tool(
                CallToolRequestParams::new("files.mkdir").with_arguments(
                    json!({ "path": "notes", "txn": txn })
                        .as_object()
                        .expect("the mkdir arguments are an object")
                        .clone(),
                ),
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
        let written = client
            .call_tool(
                CallToolRequestParams::new("files.write").with_arguments(
                    json!({ "path": "notes/lane.txt", "content": content, "txn": txn })
                        .as_object()
                        .expect("the write arguments are an object")
                        .clone(),
                ),
            )
            .await
            .expect("files.write is answered");
        assert_eq!(
            written.is_error,
            Some(false),
            "files.write succeeded: {written:?}"
        );

        let read = client
            .call_tool(
                CallToolRequestParams::new("files.read").with_arguments(
                    json!({ "path": "notes/lane.txt", "txn": txn })
                        .as_object()
                        .expect("the read arguments are an object")
                        .clone(),
                ),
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

    // Two lines per call: the `begin` line is written before the capability runs, the `end` line
    // after it. Four calls (txn.begin, mkdir, write, read) leave eight lines whose ids pair in call
    // order.
    let audit = fs::read_to_string(fixture.data.join("events.jsonl"))
        .expect("the MCP calls appended to the audit file");
    let lines: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
        .collect();
    assert_eq!(lines.len(), 8, "four calls, two lines each: {lines:?}");
    for (pair, tool) in
        lines
            .chunks(2)
            .zip(["txn.begin", "files.mkdir", "files.write", "files.read"])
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

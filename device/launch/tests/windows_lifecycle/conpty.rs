//! The ConPTY round-trip: the same installed app, a real console typed at and read back.

use super::*;

/// A tool call's arguments, in the map shape rmcp's client takes.
pub(crate) fn call_arguments(arguments: Value) -> serde_json::Map<String, Value> {
    arguments
        .as_object()
        .expect("the call arguments are a JSON object")
        .clone()
}

/// The text one tool call returned, whether it succeeded or was refused.
fn tool_text(result: &CallToolResult) -> &str {
    result
        .content
        .iter()
        .find_map(|block| block.as_text())
        .map(|text| text.text.as_str())
        .unwrap_or_else(|| panic!("the tool returned a text block: {result:?}"))
}

/// The JSON document one successful tool call returned.
pub(crate) fn tool_json(result: &CallToolResult) -> Value {
    let text = tool_text(result);
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("the tool's text is JSON ({error}): {text:?}"))
}

/// Every audit line on disk, in call order.
pub(crate) fn audit_lines(path: &Path) -> Vec<Value> {
    let audit = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("the audit file {} is readable: {error}", path.display()));
    audit
        .lines()
        .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
        .collect()
}

/// Assert that `tool` was audited as one allowed call that succeeded: a `begin` line with the call
/// id, and the matching `end` line.
pub(crate) fn assert_audited(lines: &[Value], tool: &str) {
    let begin = lines
        .iter()
        .find(|line| line["event"] == "begin" && line["tool"] == tool)
        .unwrap_or_else(|| panic!("{tool} was audited with a begin line: {lines:?}"));
    assert_eq!(begin["decision"], "allow", "{tool} was allowed: {begin}");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .unwrap_or_else(|| panic!("{tool}'s begin line has an end line: {lines:?}"));
    assert_eq!(end["ok"], true, "{tool} succeeded: {end}");
    assert!(
        end.get("error_kind").is_none(),
        "{tool}'s success carries no error kind: {end}"
    );
}

/// Whether the command reached the console: the marker appears at least twice in the raw stream.
///
/// The first occurrence is the console's echo of the typed line; the second is `cmd.exe`'s output.
/// There is no layout to match between them, because there is no stable delimiter: ConPTY echoes
/// the input and then repaints with cursor-position escapes, so the output can be preceded by
/// `ESC[?25l` rather than a newline —
/// `...>echo SUMMRISE_CONPTY_OK\r\nESC[?25lSUMMRISE_CONPTY_OKESC[7;1H...`. The test therefore
/// asserts the observable — the shell ran the command and its output reached the console — by
/// counting occurrences in the raw stream, not a frame.
pub(crate) fn console_printed(text: &str, marker: &str) -> bool {
    text.matches(marker).count() >= 2
}

/// The ids `/api/state` lists as pseudo-terminal sessions.
fn state_pty_ids(fixture: &Fixture) -> Vec<String> {
    let (status, body) =
        http_get(fixture.port, "/api/state", Some(&fixture.token)).expect("query /api/state");
    assert_eq!(status, 200, "the state document is answered: {body}");
    let state = State::parse(&body).unwrap_or_else(|error| {
        panic!("GET /api/state did not answer with a state document ({error}): {body}")
    });
    state
        .sessions
        .iter()
        .filter(|row| row.kind == SessionKind::Pty)
        .map(|row| row.id.clone())
        .collect()
}

/// Drive a real ConPTY through the installed app's `/mcp`: create a `cmd.exe` console session, type
/// one command into it, read the console's own output back with the cursor until it appears, resize
/// it, then close it — proving the session appears in and disappears from `/api/state`, and that a
/// read of the closed id is a typed refusal rather than an empty answer.
///
/// This is the same keyed, non-elevated app and the same rmcp client the files round-trip uses. The
/// marker assertion is what makes it a *console* proof rather than a wire proof: the console echoes
/// the typed `echo SUMMRISE_CONPTY_OK` once and the shell prints `SUMMRISE_CONPTY_OK` once, so the
/// second occurrence can only come from a console that ran the command.
pub(crate) fn mcp_conpty_round_trip(fixture: &Fixture) {
    // The audit is cumulative: remember where the files round-trip stopped so this section asserts
    // exactly the lines its own calls added.
    let audited_before = audit_lines(&fixture.data.join("events.jsonl")).len();

    let config = StreamableHttpClientTransportConfig::with_uri(format!(
        "http://127.0.0.1:{}/mcp",
        fixture.port
    ))
    .auth_header(fixture.token.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build the ConPTY client's runtime");
    // One program path, resolved through `%SystemRoot%` rather than PATH ordering: the capability
    // takes a program, not a command line with arguments.
    let shell = system32("cmd.exe").to_string_lossy().into_owned();

    runtime.block_on(async {
        let client = ()
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("rmcp's client completes the MCP handshake with the installed app");

        // Every machine call needs working context: the Task API is the AI client's language. The
        // client begins its task here; the session it creates and every following bare call ride
        // that current task. `txn` is internal machinery and is never named by an AI caller.
        let begun = client
            .call_tool(
                CallToolRequestParams::new("task.begin")
                    .with_arguments(call_arguments(json!({ "title": "the ConPTY round trip" }))),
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

        let created = client
            .call_tool(
                CallToolRequestParams::new("terminal.create").with_arguments(call_arguments(
                    json!({ "kind": "pty", "shell": shell, "rows": 24, "cols": 80 }),
                )),
            )
            .await
            .expect("terminal.create is answered");
        assert_eq!(
            created.is_error,
            Some(false),
            "terminal.create started a console: {created:?}"
        );
        let created = tool_json(&created);
        let id = created["id"]
            .as_str()
            .unwrap_or_else(|| panic!("create returned a session id: {created}"))
            .to_owned();
        assert!(id.starts_with("session-"), "the id is a session id: {id:?}");
        assert_eq!(
            created["kind"].as_str(),
            Some("pty"),
            "the create reports the kind of session it started: {created}"
        );
        assert_eq!(
            created["shell"].as_str(),
            Some(shell.as_str()),
            "the create reports the program it started: {created}"
        );

        // `create` writes the row before it returns, so a reader of the state document must see it
        // now — this is the row `/api/state` lists, not a test-side note.
        assert_eq!(
            state_pty_ids(fixture),
            vec![id.clone()],
            "the new session is the only pty row in state.sessions"
        );

        let command = format!("echo {CONPTY_MARKER}\r\n");
        let written = client
            .call_tool(
                CallToolRequestParams::new("terminal.write")
                    .with_arguments(call_arguments(json!({ "id": id, "data": command }))),
            )
            .await
            .expect("terminal.write is answered");
        assert_eq!(
            written.is_error,
            Some(false),
            "terminal.write reached the console: {written:?}"
        );
        assert_eq!(
            tool_json(&written)["written"].as_u64(),
            Some(command.len() as u64),
            "the whole command line was written"
        );

        // Read from the cursor the previous read returned. Each answer is only the console output
        // produced since that cursor, so the accumulated text is the live stream; a stub that
        // replayed a canned string with a frozen cursor could not grow it line by line.
        let deadline = Instant::now() + CONPTY_TIMEOUT;
        let mut cursor = 0u64;
        let mut output = String::new();
        loop {
            let read = client
                .call_tool(
                    CallToolRequestParams::new("terminal.read")
                        .with_arguments(call_arguments(json!({ "id": id, "cursor": cursor }))),
                )
                .await
                .expect("terminal.read is answered");
            assert_eq!(
                read.is_error,
                Some(false),
                "terminal.read answered the live session: {read:?}"
            );
            let read = tool_json(&read);
            let data = read["data"]
                .as_str()
                .unwrap_or_else(|| panic!("read returned text: {read}"));
            let next = read["cursor"]
                .as_u64()
                .unwrap_or_else(|| panic!("read returned a cursor: {read}"));
            assert!(
                next >= cursor,
                "the console's cursor never moves backwards: {cursor} -> {next}"
            );
            output.push_str(data);
            cursor = next;
            // The marker must reach the console twice: the echo of the typed line and cmd.exe's
            // output. ConPTY repaints with cursor escapes instead of stable line breaks, so the
            // occurrence count in the raw stream is the observable, not a layout.
            if console_printed(&output, CONPTY_MARKER) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the console never showed {CONPTY_MARKER:?} twice (the echo and the output) \
                 within {}s (cursor {cursor}); the raw output was:\n{output:?}",
                CONPTY_TIMEOUT.as_secs()
            );
            tokio::time::sleep(CONPTY_POLL_INTERVAL).await;
        }

        let resized = client
            .call_tool(
                CallToolRequestParams::new("terminal.resize")
                    .with_arguments(call_arguments(json!({ "id": id, "rows": 40, "cols": 120 }))),
            )
            .await
            .expect("terminal.resize is answered");
        assert_eq!(
            resized.is_error,
            Some(false),
            "terminal.resize was accepted: {resized:?}"
        );
        let resized = tool_json(&resized);
        assert_eq!(
            resized["rows"].as_u64(),
            Some(40),
            "the resize applied: {resized}"
        );
        assert_eq!(
            resized["cols"].as_u64(),
            Some(120),
            "the resize applied: {resized}"
        );

        let closed = client
            .call_tool(
                CallToolRequestParams::new("terminal.close")
                    .with_arguments(call_arguments(json!({ "id": id }))),
            )
            .await
            .expect("terminal.close is answered");
        assert_eq!(
            closed.is_error,
            Some(false),
            "terminal.close stopped the console: {closed:?}"
        );
        assert_eq!(
            tool_json(&closed)["closed"],
            true,
            "the close reports success"
        );

        // `close` removes the row before it returns, so the document no longer lists the session.
        let remaining = state_pty_ids(fixture);
        assert!(
            remaining.is_empty(),
            "the closed session is gone from state.sessions: {remaining:?}"
        );

        // The id is not reused. The task is still current, so the capability's typed unknown-session
        // refusal is the tool error that proves the closed, unusable session cannot be read — never
        // a successful empty read.
        let refused = client
            .call_tool(
                CallToolRequestParams::new("terminal.read")
                    .with_arguments(call_arguments(json!({ "id": id }))),
            )
            .await
            .expect("the read of a closed id is answered");
        assert_eq!(
            refused.is_error,
            Some(true),
            "a read of the closed id is refused: {refused:?}"
        );
        let refusal = tool_text(&refused);
        assert!(
            refusal.contains("task_required")
                || (refusal.contains(&id) && refusal.contains("closed")),
            "the closed session's read is refused by the gate or the capability: {refusal:?}"
        );

        client
            .cancel()
            .await
            .expect("the MCP client closes cleanly");
    });

    // Two lines per call. The section's own lines must include the task and create/close pairs (the
    // write and resize pairs too); the refused read is the one end line carrying an error kind.
    let lines = audit_lines(&fixture.data.join("events.jsonl"));
    let added = lines.get(audited_before..).unwrap_or_else(|| {
        panic!(
            "the audit file kept the earlier lines: {} lines, expected at least {audited_before}",
            lines.len()
        )
    });
    for tool in [
        "task.begin",
        "terminal.create",
        "terminal.write",
        "terminal.resize",
        "terminal.close",
    ] {
        assert_audited(added, tool);
    }
    assert!(
        added.iter().any(|line| line["event"] == "end"
            && line["ok"] == false
            && (line["error_kind"] == "task_required" || line["error_kind"] == "refused")),
        "the refused read is audited as a gate or capability refusal: {added:?}"
    );
}

use super::super::*;
use super::fixture::*;

pub(crate) use crate::test_support::pty_create;

pub(super) async fn message_json(response: reqwest::Response) -> Value {
    let body = response.text().await.expect("the SSE body is readable");
    let data = body
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .rfind(|data| !data.is_empty())
        .unwrap_or_else(|| panic!("no JSON-RPC message in {body:?}"));
    serde_json::from_str(data).expect("the SSE data is JSON")
}

pub(super) fn text_of(message: &Value) -> &str {
    message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text result: {message}"))
}

pub(super) fn txn_id_of(message: &Value) -> String {
    assert_eq!(message["result"]["isError"], false, "{message}");
    let answer: Value = serde_json::from_str(text_of(message)).expect("begin answers JSON");
    answer["txn"]
        .as_str()
        .unwrap_or_else(|| panic!("txn.begin answers an id: {answer}"))
        .to_owned()
}

pub(super) fn json_of(message: &Value) -> Value {
    serde_json::from_str(text_of(message))
        .unwrap_or_else(|error| panic!("the tool's text is JSON ({error}): {:?}", text_of(message)))
}

pub(super) fn audit_lines_of(config: &crate::config::Config) -> Vec<Value> {
    match fs::read_to_string(config.data.join("events.jsonl")) {
        Ok(contents) => contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("the audit log is readable: {error}"),
    }
}

pub(super) fn audit_lines(device: &Device) -> Vec<Value> {
    let path = device.config.data.join("events.jsonl");
    match fs::read_to_string(&path) {
        Ok(contents) => contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("the audit log is readable: {error}"),
    }
}

pub(super) fn call_traces(bus: &summrise_bus::Bus) -> Vec<String> {
    journal_of(bus)
        .into_iter()
        .filter(|event| event.kind == "call.started")
        .filter_map(|event| event.trace)
        .filter_map(|trace| trace.get("call").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

pub(super) fn read_window_of(reply: &Value) -> Value {
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    serde_json::from_str(text_of(reply)).expect("journal.read answers one JSON document")
}

#[cfg(target_os = "linux")]
pub(super) async fn session_pid(client: &mut Client, id: &str) -> i32 {
    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "echo PID=$$\n" }),
        )
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut cursor = 0u64;
    let mut output = String::new();
    while Instant::now() < deadline {
        let read = client
            .call("terminal.read", json!({ "id": id, "cursor": cursor }))
            .await;
        assert_eq!(read["result"]["isError"], false, "{read}");
        let body: Value = serde_json::from_str(text_of(&read)).expect("read is JSON");
        output.push_str(body["data"].as_str().expect("data is a string"));
        cursor = body["cursor"].as_u64().expect("cursor is a number");
        if let Some(pid) = first_number_after(&output, "PID=") {
            return pid as i32;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the shell never printed its pid; output so far: {output:?}");
}

#[cfg(target_os = "linux")]
pub(super) fn first_number_after(text: &str, marker: &str) -> Option<u32> {
    let mut rest = text;
    while let Some(index) = rest.find(marker) {
        let after = &rest[index + marker.len()..];
        let digits: String = after
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
        rest = after;
    }
    None
}

pub(super) fn human_bytes(bytes: usize) -> String {
    if bytes.is_multiple_of(1024 * 1024) {
        format!("{} MiB", bytes / (1024 * 1024))
    } else if bytes.is_multiple_of(1024) {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{bytes} bytes")
    }
}

pub(super) async fn day_of(server: &DeviceServer, start: u64, end: u64) -> Value {
    let reply = tools_call(
        server,
        "journal.day",
        json!({ "day_start_ms": start, "day_end_ms": end }),
    )
    .await;
    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    serde_json::from_str(text_of(&reply)).expect("journal.day answers one JSON document")
}

pub(super) fn journal_of(bus: &summrise_bus::Bus) -> Vec<summrise_bus::Envelope> {
    let mut subscription = bus.subscribe(1).expect("the journal replays");
    let mut events = Vec::new();
    while let Some(event) = subscription.try_next() {
        events.push(event);
    }
    events
}

/// One raw in-process call as the install door — the retained legacy bridge, NOT the `/mcp` AI
/// door. Tests of the internal transaction machinery use this so `txn.*` stays exercised after
/// H2 refuses it on AI doors.
pub(super) async fn legacy_call(server: &DeviceServer, name: &str, arguments: Value) -> Value {
    call_as(server, Caller::Owner, name, arguments).await
}

pub(super) async fn tools_call(server: &DeviceServer, name: &str, mut arguments: Value) -> Value {
    // The in-process fixture is a client too: a `Required` tool gets a working transaction of
    // the scope its arguments name, begun and ended directly on the registry (no extra audit
    // rows), so the test measures the call it asked for rather than the fixture's own pair.
    let mut txn = None;
    if summrise_core::registry::txn_policy(name) == Some(summrise_core::TxnPolicy::Required) {
        let session = summrise_core::registry::session_arg(name)
            .and_then(|argument| arguments.get(argument))
            .and_then(Value::as_str)
            .map(summrise_core::SessionRef::new);
        let opened = server
            .txns()
            .begin(
                summrise_core::Holder::install(),
                "test fixture work",
                session,
                None,
                crate::http::now_ms(),
            )
            .expect("the fixture begins a transaction");
        arguments["txn"] = json!(opened.id().as_str());
        txn = Some(opened.id().clone());
    }
    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
            Caller::Owner,
        )
        .await;
    if let Some(txn) = txn {
        let _ = server.txns().end(
            &txn,
            &summrise_core::Holder::install(),
            summrise_core::TxnState::Committed,
            None,
            None,
            crate::http::now_ms(),
        );
    }
    reply
}

pub(super) fn audit_half<'a>(lines: &'a [Value], tool: &str, event: &str) -> &'a Value {
    if event == "end" {
        // An end line names no tool: it pairs with its begin by the audit's id.
        let begin = audit_half(lines, tool, "begin");
        return lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begin["id"])
            .unwrap_or_else(|| panic!("{tool}'s end line is in {lines:?}"));
    }
    lines
        .iter()
        .find(|line| line["tool"] == tool && line["event"] == event)
        .unwrap_or_else(|| panic!("{tool}'s {event} line is in {lines:?}"))
}

use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[cfg(unix)]
#[tokio::test]
async fn a_pty_session_round_trips_through_mcp() {
    let device = start("mcp-pty-round-trip").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let created = client
        .call(
            "terminal.create",
            json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
    assert_eq!(created["kind"], "pty", "create reports the kind it started");
    assert_eq!(created["shell"], "/bin/sh");
    let id = created["id"]
        .as_str()
        .expect("create answers the id")
        .to_owned();

    // The device is the only writer of state.json: a live session is in it immediately.
    let saved: Value = serde_json::from_str(
        &fs::read_to_string(device.config.data.join("state.json"))
            .expect("the create wrote the state document"),
    )
    .expect("the state document is JSON");
    assert!(
        saved["sessions"]
            .as_array()
            .expect("sessions is an array")
            .iter()
            .any(|row| row["id"].as_str() == Some(id.as_str())
                && row["kind"] == "pty"
                && row["state"] == "attached"),
        "the live session is in the state document: {saved}"
    );

    // The command's text does not contain its output (`SUMMRISE$((6*7))`), so finding
    // `SUMMRISE42` proves the shell executed it rather than the PTY echoing it.
    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "echo SUMMRISE$((6*7))\n" }),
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
        assert_eq!(
            body["alive"], true,
            "a live session says it is alive: {body}"
        );
        assert_eq!(
            body["exit_code"],
            Value::Null,
            "a live session has no exit code: {body}"
        );
        assert_eq!(
            body["signal"],
            Value::Null,
            "a live session ended on no signal: {body}"
        );
        output.push_str(body["data"].as_str().expect("data is a string"));
        let next = body["cursor"].as_u64().expect("cursor is a number");
        assert!(next >= cursor, "a cursor never moves backwards");
        cursor = next;
        if output.contains("SUMMRISE42") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        output.contains("SUMMRISE42"),
        "the shell's output arrives through MCP: {output:?}"
    );

    // `limit` pages the retained tail through the tool surface: a page is capped, its cursor
    // advances by exactly its bytes, and the next page continues where it ended.
    let first = client
        .call(
            "terminal.read",
            json!({ "id": id, "cursor": 0, "limit": 3 }),
        )
        .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let first: Value = serde_json::from_str(text_of(&first)).expect("read is JSON");
    let first_data = first["data"]
        .as_str()
        .expect("data is a string")
        .as_bytes()
        .to_vec();
    let first_bytes = BASE64
        .decode(first["data_base64"].as_str().expect("base64 is a string"))
        .expect("the page's bytes are base64");
    assert_eq!(first_bytes, first_data);
    assert_eq!(first_data.len(), 3, "the page is exactly the cap: {first}");
    assert_eq!(
        first["cursor"],
        json!(3),
        "the page's cursor advances by its bytes: {first}"
    );

    let second = client
        .call(
            "terminal.read",
            json!({ "id": id, "cursor": 3, "limit": 3 }),
        )
        .await;
    assert_eq!(second["result"]["isError"], false, "{second}");
    let second: Value = serde_json::from_str(text_of(&second)).expect("read is JSON");
    let second_data = second["data"]
        .as_str()
        .expect("data is a string")
        .as_bytes()
        .to_vec();
    assert_eq!(
        second["cursor"],
        json!(6),
        "the second page continues from the first: {second}"
    );

    // No limit is unchanged: the whole retained tail, ending at the stream end, and the pages
    // it contains are its prefix.
    let whole = client
        .call("terminal.read", json!({ "id": id, "cursor": 0 }))
        .await;
    assert_eq!(whole["result"]["isError"], false, "{whole}");
    let whole: Value = serde_json::from_str(text_of(&whole)).expect("read is JSON");
    let whole_data = whole["data"]
        .as_str()
        .expect("data is a string")
        .as_bytes()
        .to_vec();
    let mut pages = first_data;
    pages.extend_from_slice(&second_data);
    assert!(
        whole_data.starts_with(&pages),
        "the pages are the start of the no-limit answer"
    );
    assert_eq!(
        whole["cursor"].as_u64(),
        Some(whole_data.len() as u64),
        "a no-limit read from the retained start ends at the stream end: {whole}"
    );

    // A zero page would answer nothing at the same cursor forever; it is refused as an
    // argument, not answered as an empty page a paging loop could spin on.
    let zero = client
        .call(
            "terminal.read",
            json!({ "id": id, "cursor": 0, "limit": 0 }),
        )
        .await;
    assert_eq!(
        zero["error"]["code"],
        json!(-32602),
        "a zero limit is an argument error: {zero}"
    );
    assert!(
        zero["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("at least 1")),
        "the sentence names the rule: {zero}"
    );

    let resized = client
        .call(
            "terminal.resize",
            json!({ "id": id, "rows": 40, "cols": 120 }),
        )
        .await;
    assert_eq!(resized["result"]["isError"], false, "{resized}");
    let resized: Value = serde_json::from_str(text_of(&resized)).expect("resize is JSON");
    assert_eq!(resized["rows"], 40);
    assert_eq!(resized["cols"], 120);

    let listed = client.call("terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    let session = sessions
        .as_array()
        .and_then(|sessions| sessions.first())
        .unwrap_or_else(|| panic!("the live session is listed: {sessions}"));
    assert_eq!(session["id"], id);
    assert_eq!(session["kind"], "pty", "the list names the session's kind");
    assert!(
        session["started_at_ms"]
            .as_u64()
            .is_some_and(|started| started > 0),
        "the list names when the session started: {session}"
    );
    assert_eq!(
        session.as_object().expect("a list row is an object").len(),
        7,
        "the list row is the six base fields plus task_id for a task-owned session: {session}"
    );
    assert!(
        session["task_id"]
            .as_str()
            .is_some_and(|task| task.starts_with("task-")),
        "a session opened by a bare AI call is attributed to its auto task: {session}"
    );
    assert_eq!(
        session["holder"],
        json!({ "kind": "install", "token_id": null }),
        "the install door opened this session: {session}"
    );
    assert_eq!(
        session["owner_label"], "the install door",
        "the list names the owner in plain words: {session}"
    );
    assert!(session["goal"].is_null(), "no goal was declared: {session}");
    let closed = client.call("terminal.close", json!({ "id": id })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let closed: Value = serde_json::from_str(text_of(&closed)).expect("close is JSON");
    // Task API: a session opened by a bare AI call has no legacy transaction to abort, and
    // `txn` is internal — close reports the absence instead of an internal txn id.
    assert!(
        closed["txn_aborted"].is_null(),
        "an AI close of a bare session reports no aborted transaction: {closed}"
    );

    let listed = client.call("terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert_eq!(sessions, json!([]), "a closed session is not listed");

    let saved: Value = serde_json::from_str(
        &fs::read_to_string(device.config.data.join("state.json"))
            .expect("the close updated the state document"),
    )
    .expect("the state document is JSON");
    assert_eq!(
        saved["sessions"],
        json!([]),
        "a closed session's row is gone: {saved}"
    );

    let after = client
        .call("terminal.read", json!({ "id": id, "cursor": cursor }))
        .await;
    assert_eq!(after["result"]["isError"], true, "{after}");
    // Task API: the closed session is gone, so the next AI read is refused as an unknown or
    // closed session (the legacy "txn_ended" vocabulary belonged to the internal txn path).
    assert!(
        text_of(&after).contains("has been closed"),
        "a closed session is refused on its next AI read: {after}"
    );
}
#[tokio::test]
async fn a_session_records_the_door_that_opened_it() {
    let (server, _config, _dir) = console_server("mcp-session-holder-doors");
    let scopes = vec![
        "terminal.create".to_owned(),
        "terminal.list".to_owned(),
        "terminal.close".to_owned(),
        "txn.begin".to_owned(),
    ];
    let grant = summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: scopes.clone(),
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: true,
        nonce: String::new(),
        grant_epoch: 0,
    };
    let console = Caller::Console {
        token_id: "operator",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };
    let token = Caller::Console {
        token_id: "tok-7f",
        scopes: &scopes,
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

    let doors: [(&str, Caller<'_>, &str, Option<&str>); 5] = [
        ("install", Caller::Owner, "install", None),
        ("console", console, "console", Some("operator")),
        ("token", token, "token", Some("tok-7f")),
        ("grant", grant_door, "grant", None),
        ("mesh", mesh, "mesh", None),
    ];
    for (door, caller, kind, token_id) in doors {
        let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
        assert_eq!(created["result"]["isError"], false, "{door}: {created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        let listed = call_as(&server, caller, "terminal.list", json!({})).await;
        assert_eq!(listed["result"]["isError"], false, "{door}: {listed}");
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        let session = sessions
            .as_array()
            .and_then(|sessions| sessions.iter().find(|session| session["id"] == id.as_str()))
            .unwrap_or_else(|| panic!("{door}: the new session is listed: {sessions}"));
        assert_eq!(session["holder"]["kind"], kind, "{door}: {session}");
        assert_eq!(
            session["holder"]["token_id"],
            json!(token_id),
            "{door}: {session}"
        );

        let begun = call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": id.as_str(), "purpose": "close the session this test opened" }),
        )
        .await;
        assert_eq!(begun["result"]["isError"], false, "{door}: {begun}");

        let closed = call_as(
            &server,
            caller,
            "terminal.close",
            json!({ "id": id.as_str() }),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{door}: {closed}");
    }
}
#[tokio::test]
async fn an_ssh_session_round_trips_through_mcp() {
    use std::time::{Duration, Instant};

    use crate::capabilities::ssh::test_support::TestServer;

    let server = TestServer::start_password("mcp-password").await;
    let device = start("mcp-ssh-round-trip").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let created = client
        .call(
            "terminal.create",
            json!({
                "kind": "ssh",
                "host": "127.0.0.1",
                "port": server.port(),
                "user": "tester",
                "auth": { "kind": "password", "password": "mcp-password" },
                "rows": 24,
                "cols": 80,
            }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
    assert_eq!(created["kind"], "ssh", "create reports the kind it started");
    assert_eq!(
        created["shell"],
        format!("tester@127.0.0.1:{}", server.port()),
        "the label names the remote target"
    );
    let id = created["id"]
        .as_str()
        .expect("create answers the id")
        .to_owned();

    // The first connection pinned the host key in the device's own data directory.
    let known = fs::read_to_string(device.config.data.join("known_hosts.json"))
        .expect("the first SSH connection wrote the known-hosts store");
    assert!(
        known.contains(server.fingerprint()),
        "the store pins the key the device checked: {known}"
    );

    let saved: Value = serde_json::from_str(
        &fs::read_to_string(device.config.data.join("state.json"))
            .expect("the create wrote the state document"),
    )
    .expect("the state document is JSON");
    assert!(
        saved["sessions"]
            .as_array()
            .expect("sessions is an array")
            .iter()
            .any(|row| row["id"].as_str() == Some(id.as_str())
                && row["kind"] == "ssh"
                && row["state"] == "attached"),
        "the live SSH session is in the state document: {saved}"
    );

    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "echo MCP-SSH-MARK\n" }),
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
        if output.contains("MCP-SSH-MARK") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        output.contains("MCP-SSH-MARK"),
        "the remote output arrives through MCP: {output:?}"
    );

    let resized = client
        .call(
            "terminal.resize",
            json!({ "id": id, "rows": 40, "cols": 120 }),
        )
        .await;
    assert_eq!(resized["result"]["isError"], false, "{resized}");

    let listed = client.call("terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    let session = sessions
        .as_array()
        .and_then(|sessions| sessions.first())
        .unwrap_or_else(|| panic!("the live session is listed: {sessions}"));
    assert_eq!(session["id"], id);
    assert_eq!(session["kind"], "ssh", "the list names the session's kind");

    let closed = client.call("terminal.close", json!({ "id": id })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let listed = client.call("terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert_eq!(sessions, json!([]), "a closed session is not listed");

    server.stop().await;
}
#[tokio::test]
async fn creating_an_unimplemented_session_kind_is_a_typed_refusal() {
    let device = start("mcp-terminal-kind").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let refused = client
        .call("terminal.create", json!({ "kind": "telnet" }))
        .await;

    assert!(
        refused.get("error").is_none(),
        "the call routed to the capability, so the refusal is a tool result: {refused}"
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let refusal = text_of(&refused);
    assert!(
        refusal.contains("not supported"),
        "the refusal is the capability's typed not-supported error: {refusal:?}"
    );
    assert!(
        refusal.contains("telnet")
            && refusal.contains("pty")
            && refusal.contains("ssh")
            && refusal.contains("serial"),
        "it names the kind it refused and the kinds it supports: {refusal:?}"
    );
    assert!(
        audit_lines(&device)
            .iter()
            .filter(|line| line["event"] == "end" && line["tool"] != "task.begin")
            .all(|line| line["ok"] == false && line["error_kind"] == "refused"),
        "the refusal is audited as a refused call (the fixture task.begin end is not the subject)"
    );
}
#[tokio::test]
async fn an_ssh_create_missing_its_target_is_an_arguments_error() {
    let device = start("mcp-terminal-ssh-args").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // A missing field is malformed arguments, so it is a JSON-RPC invalid-params error rather
    // than a tool result: nothing reached the capability.
    let refused = client
        .call("terminal.create", json!({ "kind": "ssh" }))
        .await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let refusal = refused["error"]["message"]
        .as_str()
        .expect("the error has a message");
    assert!(
        refusal.contains("host is required"),
        "the refusal names the missing field: {refusal:?}"
    );
    assert!(
        refusal.contains("kind is ssh"),
        "the refusal names the kind that needs it: {refusal:?}"
    );

    let with_pty_shell = client
        .call(
            "terminal.create",
            json!({ "kind": "ssh", "shell": "/bin/sh" }),
        )
        .await;
    assert_eq!(with_pty_shell["error"]["code"], -32602, "{with_pty_shell}");

    // A pty cannot be given the remote half's fields: ignoring them would make a typo look
    // like a successful local session.
    let pty_with_host = client
        .call(
            "terminal.create",
            json!({ "kind": "pty", "host": "example.test" }),
        )
        .await;
    assert_eq!(pty_with_host["error"]["code"], -32602, "{pty_with_host}");
}
#[tokio::test]
async fn a_serial_create_requires_a_port_path_and_keeps_the_kinds_apart() {
    let device = start("mcp-terminal-serial-args").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // An absent port names the field and the kind that needs it.
    let missing = client
        .call("terminal.create", json!({ "kind": "serial" }))
        .await;
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    let refusal = missing["error"]["message"]
        .as_str()
        .expect("the error has a message");
    assert!(
        refusal.contains("port is required") && refusal.contains("kind is serial"),
        "the refusal names the missing field and its kind: {refusal:?}"
    );

    // A serial port is a path, never a TCP port number.
    let numeric = client
        .call("terminal.create", json!({ "kind": "serial", "port": 22 }))
        .await;
    assert_eq!(numeric["error"]["code"], -32602, "{numeric}");
    let refusal = numeric["error"]["message"]
        .as_str()
        .expect("the error has a message");
    assert!(
        refusal.contains("port path as a string"),
        "the refusal says what a serial port is: {refusal:?}"
    );

    // The serial framing fields are not silently ignored on a kind that has no serial line.
    for kind in ["pty", "ssh"] {
        let framed = client
            .call("terminal.create", json!({ "kind": kind, "baud": 9600 }))
            .await;
        assert_eq!(framed["error"]["code"], -32602, "{kind}: {framed}");
        let refusal = framed["error"]["message"]
            .as_str()
            .expect("the error has a message");
        assert!(
            refusal.contains("for kind serial"),
            "{kind}'s refusal says where the framing belongs: {refusal:?}"
        );
    }

    // An absent path is the capability's typed refusal, not an arguments error: the call
    // reached the serial backend, which is where the OS message lives.
    let absent = device.config.data.join("no-such-serial-port");
    let absent = absent.to_str().expect("the fixture path is UTF-8");
    let refused = client
        .call(
            "terminal.create",
            json!({ "kind": "serial", "port": absent }),
        )
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let refusal = text_of(&refused);
    assert!(
        refusal.contains(absent) && refusal.contains("could not be opened"),
        "the refusal names the port and keeps the OS report: {refusal:?}"
    );
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_serial_session_round_trips_through_mcp() {
    use std::time::{Duration, Instant};

    use nix::poll::{poll, PollFd, PollFlags};

    let device = start("mcp-serial-round-trip").await;
    let pair = nix::pty::openpty(None, None).expect("a pty pair is created");
    let path = nix::unistd::ttyname(pair.slave).expect("the pty slave has a path");
    let port = path.to_str().expect("the pty path is UTF-8").to_owned();
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let created = client
        .call(
            "terminal.create",
            json!({
                "kind": "serial",
                "port": port,
                "baud": 115200,
                "parity": "none",
                "data_bits": 8,
                "stop_bits": 1,
            }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
    assert_eq!(
        created["kind"], "serial",
        "create reports the kind it started"
    );
    assert_eq!(created["shell"], port, "the label names the port it opened");
    let id = created["id"]
        .as_str()
        .expect("create answers the id")
        .to_owned();

    let saved: Value = serde_json::from_str(
        &fs::read_to_string(device.config.data.join("state.json"))
            .expect("the create wrote the state document"),
    )
    .expect("the state document is JSON");
    assert!(
        saved["sessions"]
            .as_array()
            .expect("sessions is an array")
            .iter()
            .any(|row| row["id"].as_str() == Some(id.as_str())
                && row["kind"] == "serial"
                && row["state"] == "attached"),
        "the live serial session is in the state document: {saved}"
    );

    // Device -> line: the bytes written through MCP reach the far end of the pty.
    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "MCP-SERIAL-DOWN\n" }),
        )
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut received = Vec::new();
    while Instant::now() < deadline
        && !String::from_utf8_lossy(&received).contains("MCP-SERIAL-DOWN")
    {
        let mut fds = [PollFd::new(pair.master, PollFlags::POLLIN)];
        if poll(&mut fds, 100).expect("polling the pty master") == 0 {
            continue;
        }
        let mut buffer = [0u8; 256];
        let read = nix::unistd::read(pair.master, &mut buffer).expect("the far end reads the line");
        received.extend_from_slice(&buffer[..read]);
    }
    assert!(
        String::from_utf8_lossy(&received).contains("MCP-SERIAL-DOWN"),
        "the session's write reached the line: {:?}",
        String::from_utf8_lossy(&received)
    );

    // Line -> device: the far end's answer arrives through terminal.read.
    nix::unistd::write(pair.master, b"MCP-SERIAL-UP\n").expect("the far end writes the line");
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
        if output.contains("MCP-SERIAL-UP") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        output.contains("MCP-SERIAL-UP"),
        "the line's answer arrives through MCP: {output:?}"
    );

    // A serial line has no window; a uniform client's resize is a successful no-op, not an
    // error it would have to special-case.
    let resized = client
        .call(
            "terminal.resize",
            json!({ "id": id, "rows": 40, "cols": 120 }),
        )
        .await;
    assert_eq!(resized["result"]["isError"], false, "{resized}");
    let resized: Value = serde_json::from_str(text_of(&resized)).expect("resize is JSON");
    assert_eq!(resized["rows"], 40);
    assert_eq!(resized["cols"], 120);

    let listed = client.call("terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    let session = sessions
        .as_array()
        .and_then(|sessions| sessions.first())
        .unwrap_or_else(|| panic!("the live session is listed: {sessions}"));
    assert_eq!(session["id"], id);
    assert_eq!(
        session["kind"], "serial",
        "the list names the session's kind"
    );

    let closed = client.call("terminal.close", json!({ "id": id })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let closed: Value = serde_json::from_str(text_of(&closed)).expect("close is JSON");
    // Task API: a session opened by a bare AI call has no legacy transaction to abort, and
    // `txn` is internal — close reports the absence instead of an internal txn id.
    assert!(
        closed["txn_aborted"].is_null(),
        "an AI close of a bare session reports no aborted transaction: {closed}"
    );
    let listed = client.call("terminal.list", json!({})).await;
    let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert_eq!(sessions, json!([]), "a closed session is not listed");

    let after = client
        .call("terminal.read", json!({ "id": id, "cursor": cursor }))
        .await;
    assert_eq!(after["result"]["isError"], true, "{after}");
    // Task API: the closed session is gone, so the next AI read is refused as an unknown or
    // closed session (the legacy "txn_ended" vocabulary belonged to the internal txn path).
    assert!(
        text_of(&after).contains("has been closed"),
        "a closed session is refused on its next AI read: {after}"
    );

    let _ = nix::unistd::close(pair.master);
    let _ = nix::unistd::close(pair.slave);
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_stalled_pty_write_is_bounded_and_the_api_keeps_answering() {
    use nix::sys::signal::{kill, Signal};
    use nix::unistd::Pid;

    let device = start_with_limits(
        "mcp-pty-write-stall",
        terminal::Limits {
            write_timeout_ms: 250,
            ..terminal::Limits::default()
        },
    )
    .await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let created = client
        .call(
            "terminal.create",
            json!({ "kind": "pty", "shell": "/bin/sh" }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
    let id = created["id"]
        .as_str()
        .expect("create answers the id")
        .to_owned();

    // `terminal.list` reports no pid by design, so the shell names itself through the session
    // it serves; the echoed command's `$$` is skipped because it is not a number.
    let pid = session_pid(&mut client, &id).await;
    kill(Pid::from_raw(pid), Signal::SIGSTOP).expect("the shell is stopped");
    // Wait for the stop to be observable before the write: a signal is delivered asynchronously,
    // and a shell still running for a few more instructions could drain the input.
    let mut stopped = false;
    for _ in 0..100 {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat"))
            .expect("the stopped shell's stat is readable");
        let state = stat
            .rsplit_once(')')
            .expect("a stat line has a comm")
            .1
            .split_whitespace()
            .next()
            .expect("a stat line has a state");
        if state == "T" {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(stopped, "the shell is stopped before the write");

    // The PTY's buffered input path may absorb the whole megabyte inside the shortened bound, or
    // the bound may fire first. Both are valid; what must never pass is a call that hangs, so
    // the write and the health probe share a wall-clock deadline.
    let started = Instant::now();
    let data = "x".repeat(1024 * 1024);
    let write = client.call("terminal.write", json!({ "id": id, "data": data }));
    let health_url = format!("{}/api/health", device.mcp_url.trim_end_matches("/mcp"));
    let health = async {
        // Let the write handler take its blocking task first; after 100 ms the write is either
        // still in flight or already done, and health must answer either way.
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::time::timeout(Duration::from_secs(2), reqwest::get(&health_url))
            .await
            .expect("health answers while or after the write")
            .expect("the health request completes")
    };
    let (message, response) = tokio::time::timeout(Duration::from_secs(6), async {
        tokio::join!(write, health)
    })
    .await
    .expect("a stalled write must return, not hang");
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "the call is bounded, not tied to the shell's throughput: {:?}",
        started.elapsed()
    );

    assert!(
        response.status().is_success(),
        "the device still serves /api/health around a stalled write: {}",
        response.status()
    );
    match message["result"]["isError"].as_bool() {
        Some(true) => {
            let refusal = text_of(&message);
            assert!(
                refusal.contains("did not finish") || refusal.contains("still blocked"),
                "a refusal is the typed write error: {message}"
            );
            assert!(
                refusal.contains(&id),
                "the refusal names the session: {message}"
            );
        }
        Some(false) => {
            let body: Value =
                serde_json::from_str(text_of(&message)).expect("a write result is JSON");
            assert_eq!(
                body["written"],
                1024 * 1024,
                "a completed write reports every byte it accepted: {message}"
            );
        }
        other => panic!("a tool result is an isError boolean, not {other:?}: {message}"),
    }

    // Resume the shell so any parked task can finish, then close the session.
    kill(Pid::from_raw(pid), Signal::SIGCONT).expect("the shell resumes");
    let closed = client.call("terminal.close", json!({ "id": id })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}
#[tokio::test]
async fn a_call_naming_another_session_is_refused() {
    let (server, config, _dir) = console_server("mcp-gate-session-mismatch");
    let first = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let second = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": first, "purpose": "work on the first" }),
        )
        .await,
    );

    let refused = legacy_call(
        &server,
        "terminal.write",
        json!({ "id": second, "txn": txn, "data": "echo wrong\n" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        text_of(&refused).contains("another session"),
        "the refusal names the rule: {}",
        text_of(&refused)
    );
    let lines = audit_lines_of(&config);
    let end = audit_half(&lines, "terminal.write", "end");
    assert_eq!(end["error_kind"], "txn_session_mismatch", "{end}");
    assert_eq!(end["txn"], json!(txn), "the denial carries the txn: {end}");
}
/// **A CLIENT THAT RESOLVED NO TRANSACTION IS TOLD THE SESSION FIX (round 27).** The refusal is
/// the gate's, so it precedes the capability: the file is not written, the audit's end row names
/// the kind, and no transaction was invented to carry a call that has none.
#[tokio::test]
async fn a_clients_session_less_call_is_refused_with_the_session_fix() {
    let (server, config, _dir) = console_server("mcp-gate-client-session");
    let scopes = vec!["files.write".to_owned()];
    let caller = Caller::Console {
        token_id: "tok-client",
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };

    let refused = call_as(
        &server,
        caller,
        "files.write",
        json!({ "path": "outside-a-session.txt", "content": "x" }),
    )
    .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let sentence = text_of(&refused);
    assert!(
        sentence.starts_with("files.write: session_required: "),
        "the refusal is the gate's typed one: {sentence:?}"
    );
    for fix in ["terminal.create", "txn.begin {session, purpose}", "`txn`"] {
        assert!(
            sentence.contains(fix),
            "the refusal names the fix {fix:?}: {sentence:?}"
        );
    }
    assert!(
        sentence.contains("if the machine restarted, its sessions and transactions were reset"),
        "the refusal explains a restart resets both: {sentence:?}"
    );
    assert!(
        sentence.contains("create a new session and transaction"),
        "the refusal says what to do after a restart: {sentence:?}"
    );
    assert!(
        !sentence.contains("txn.begin {purpose}"),
        "a client is not offered the machine's form: {sentence:?}"
    );
    assert!(
        !config.files_root.join("outside-a-session.txt").exists(),
        "a refused call did not run"
    );

    let lines = audit_lines_of(&config);
    let begin = audit_half(&lines, "files.write", "begin");
    assert_eq!(begin["decision"], "deny", "{begin}");
    assert!(
        begin["txn"].is_null(),
        "a client's session-less call carries no transaction: {begin}"
    );
    assert_eq!(
        audit_half(&lines, "files.write", "end")["error_kind"],
        "session_required",
        "the kind is the rule's name, not a missing transaction"
    );
}

/// **AN UNKNOWN TERMINAL SESSION SAYS A RESTART RESETS SESSIONS.**
///
/// The capability's own refusal keeps its `refused` error kind and the existing unknown-session
/// wording, and appends the restart hint with the next action.
#[tokio::test]
async fn an_unknown_terminal_session_names_the_restart_reset() {
    let device = start("mcp-terminal-unknown-restart").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let refused = client
        .call_raw(
            "terminal.goal",
            json!({ "id": "session-999999", "action": "set", "goal": "after the restart" }),
        )
        .await;

    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let sentence = text_of(&refused);
    assert!(
        sentence.starts_with("terminal.goal: session session-999999 is unknown or has been closed"),
        "the refusal still names the unknown session: {sentence}"
    );
    assert!(
        sentence.contains("if the machine restarted, its sessions were reset"),
        "the refusal explains a restart resets sessions: {sentence}"
    );
    assert!(
        sentence.contains("open a new session with `terminal.create`"),
        "the refusal names the next action: {sentence}"
    );
    let lines = audit_lines(&device);
    let end = audit_half(&lines, "terminal.goal", "end");
    assert_eq!(
        end["error_kind"], "refused",
        "the error kind is unchanged: {end}"
    );
}

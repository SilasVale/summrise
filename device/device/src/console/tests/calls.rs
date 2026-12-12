//! Console tests: one call over the channel: grants, admission, audit and answers.

use super::*;

#[tokio::test]
async fn a_granted_files_read_is_executed_over_the_channel() {
    let (server, config, _dir) = fixture("console-read");
    let txn = begin_frame_session(&server).await;
    fs::write(
        config.files_root.join("notes.txt"),
        "hello over the channel",
    )
    .expect("the fixture file is written");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );

    let mut connection = console.next().await;
    assert_eq!(
        connection.uri,
        format!("/devices/{}/channel", device_id()),
        "the device dials the channel its registration names"
    );
    assert_eq!(
        connection.authorization,
        Some(format!("Bearer {}", token())),
        "the registration token is the only credential on the channel"
    );

    send_frame(
        &mut connection.socket,
        json!({
            "id": 7,
            "mcp": with_txn(read_call(99, "notes.txt"), &txn),
            "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 7, "the frame id is echoed: {reply}");
    assert_eq!(reply["result"]["id"], 99);
    assert_eq!(
        reply["result"]["result"]["content"][0]["text"], "hello over the channel",
        "{reply}"
    );
    let lines = audit_lines(&config);
    assert_eq!(lines[0]["decision"], "allow");
    handle.abort();
}

/// **THE ANSWER FRAME NAMES THE MACHINE'S POSITION (round 9).** The console's audit line is
/// written from this frame, so it carries the outcome half's journal `seq` — beside the JSON-RPC
/// body, never inside it: an MCP client's tool result must not grow a Summrise field.
#[tokio::test]
async fn an_answer_frame_names_the_outcome_half_s_sequence() {
    let (server, config, _dir) = fixture("console-journal-seq");
    let txn = begin_frame_session(&server).await;
    fs::write(config.files_root.join("notes.txt"), "read by position")
        .expect("the fixture file is written");
    let bus =
        Arc::new(summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"));
    let server = server.with_bus(Some(Arc::clone(&bus)));
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server,
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;
    let trace = "console-round9-frame-1";
    send_frame(
        &mut connection.socket,
        json!({
            "id": 11,
            "mcp": with_txn(read_call(110, "notes.txt"), &txn),
            "trace": trace,
            "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
        }),
    )
    .await;
    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 11, "the frame id is echoed: {reply}");
    assert_eq!(
        reply["result"]["result"]["content"][0]["text"], "read by position",
        "{reply}"
    );
    assert!(
        reply["result"].get("journal_seq").is_none(),
        "the JSON-RPC body carries no Summrise field: {reply}"
    );
    let seq = reply["journal_seq"]
        .as_u64()
        .unwrap_or_else(|| panic!("the frame names the machine's sequence: {reply}"));

    let mut subscription = bus.subscribe(1).expect("the journal replays");
    let mut finished = None;
    while let Some(event) = subscription.try_next() {
        let call = event
            .trace
            .as_ref()
            .and_then(|trace| trace.get("call"))
            .and_then(Value::as_str);
        if event.kind == "call.finished" && call == Some(trace) {
            finished = Some(event.seq);
        }
    }
    assert_eq!(
        Some(seq),
        finished,
        "the frame's seq is the outcome half's own, not the started half's"
    );

    // A refused call reaches its outcome half too: the journal writes `call.denied`, and the
    // frame names that half's sequence. A fresh nonce keeps the replay check out of the way.
    let denial = signed_by(
        &signing(),
        Grant {
            device_id: device_id(),
            tools: vec!["no.such.tool".to_owned()],
            expires_at_ms: now_ms() as u64 + 60_000,
            allow_destructive: false,
            nonce: "6b6b".repeat(8),
            grant_epoch: 0,
        },
    );
    let denied_trace = "console-round9-frame-2";
    send_frame(
        &mut connection.socket,
        json!({
            "id": 12,
            "mcp": json!({
                "jsonrpc": "2.0",
                "id": 112,
                "method": "tools/call",
                "params": { "name": "no.such.tool", "arguments": {} },
            }),
            "trace": denied_trace,
            "grant": denial,
        }),
    )
    .await;
    let refused = next_frame(&mut connection.socket).await;
    assert!(
        refused["error"].is_object(),
        "an unknown tool is refused: {refused}"
    );
    assert!(
        refused["journal_seq"].as_u64().is_some(),
        "a refusal that reached its outcome half names its sequence: {refused}"
    );
    let mut subscription = bus.subscribe(1).expect("the journal replays");
    let mut denied = None;
    while let Some(event) = subscription.try_next() {
        let call = event
            .trace
            .as_ref()
            .and_then(|trace| trace.get("call"))
            .and_then(Value::as_str);
        if event.kind == "call.denied" && call == Some(denied_trace) {
            denied = Some(event.seq);
        }
    }
    assert_eq!(
        refused["journal_seq"].as_u64(),
        denied,
        "the refused frame names the denied half's own seq: {refused}"
    );
    handle.abort();
}

/// A captured frame is one consent: the same signed grant sent twice runs once, and the second
/// arrival is refused by name. Without the nonce this is the call that ran twice.
#[tokio::test]
async fn the_same_signed_frame_twice_runs_once() {
    let (server, config, _dir) = fixture("console-replay");
    let txn = begin_frame_session(&server).await;
    fs::write(config.files_root.join("notes.txt"), "read once")
        .expect("the fixture file is written");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;
    let frame = json!({
        "id": 31,
        "mcp": with_txn(read_call(130, "notes.txt"), &txn),
        "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
    });

    send_frame(&mut connection.socket, frame.clone()).await;
    let first = next_frame(&mut connection.socket).await;
    assert_eq!(first["result"]["id"], 130, "{first}");

    send_frame(&mut connection.socket, frame).await;
    let second = next_frame(&mut connection.socket).await;
    assert_eq!(
        second["error"]["error"]["code"], -32001,
        "the replayed frame is refused: {second}"
    );
    assert!(
        second["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("already been used")),
        "{second}"
    );

    let lines = audit_lines(&config);
    assert_eq!(lines.len(), 4, "two calls, two lines each: {lines:?}");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[1]["ok"], true);
    assert_eq!(lines[2]["decision"], "deny");
    assert_eq!(lines[3]["error_kind"], "replay");
    handle.abort();
}

#[tokio::test]
async fn a_console_call_is_audited_as_the_console_transport() {
    let (server, config, _dir) = fixture("console-audit-transport");
    fs::write(config.files_root.join("notes.txt"), "over the channel")
        .expect("the fixture file is written");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 21,
            "mcp": read_call(120, "notes.txt"),
            "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["result"]["id"], 120, "{reply}");
    let lines = audit_lines(&config);
    assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
    for line in &lines {
        assert_eq!(
            line["transport"], "console",
            "a console call is not a loopback one and the log must say so: {lines:?}"
        );
        assert!(
            line.get("peer").is_none(),
            "the console WebSocket authenticates the console, not a mesh peer: {lines:?}"
        );
    }
    handle.abort();
}

#[tokio::test]
async fn a_granted_state_get_is_the_console_device_page() {
    let (server, config, _dir) = fixture("console-state-get");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 9,
            "mcp": state_call(101),
            "grant": grant(&["state.get"], now_ms() as u64 + 60_000),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 9, "the frame id is echoed: {reply}");
    assert_eq!(reply["result"]["id"], 101);
    assert!(
        reply["result"]["result"]["isError"] != true,
        "the granted read succeeds: {reply}"
    );
    let document: Value = serde_json::from_str(
        reply["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("state.get returns text: {reply}")),
    )
    .expect("state.get returns one JSON document");
    assert_eq!(
        document["state"]["install"]["dir"],
        config.install.display().to_string(),
        "the console reads the same document /api/state would answer: {document}"
    );
    assert_eq!(document["health"]["status"], "ok", "{document}");
    assert_eq!(
        document["health"]["poisoned"], false,
        "a readable document is not poisoned: {document}"
    );
    let lines = audit_lines(&config);
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[0]["tool"], "state.get");
    handle.abort();
}

#[tokio::test]
async fn an_ungranted_state_get_is_refused_before_it_runs() {
    let (server, config, _dir) = fixture("console-state-get-outside");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 10,
            "mcp": state_call(102),
            "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 10);
    assert_eq!(
        reply["error"]["error"]["code"], -32001,
        "a tool outside the grant is refused: {reply}"
    );
    let lines = audit_lines(&config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["tool"], "state.get");
    handle.abort();
}

#[tokio::test]
async fn a_tool_outside_the_grant_is_refused_before_it_runs_and_audited_deny() {
    let (server, config, _dir) = fixture("console-outside");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 8,
            "mcp": write_call(100, "denied.txt"),
            "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 8);
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        !config.files_root.join("denied.txt").exists(),
        "a tool outside the grant must not reach the capability"
    );
    let lines = audit_lines(&config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["tool"], "files.write");
    assert_eq!(lines[1]["ok"], false);
    handle.abort();
}

#[tokio::test]
async fn a_grant_that_consents_to_destruction_runs_files_write() {
    let (server, config, _dir) = fixture("console-destructive-allowed");
    let txn = begin_frame_session(&server).await;
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 12,
            "mcp": with_txn(
                write_call_with(104, "consented.txt", "written with consent"),
                &txn,
            ),
            "grant": grant_allowing(
                &["files.write"],
                now_ms() as u64 + 60_000,
                true,
            ),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 12);
    assert_eq!(reply["result"]["id"], 104, "{reply}");
    assert_eq!(
        fs::read_to_string(config.files_root.join("consented.txt"))
            .expect("a consented destructive call writes"),
        "written with consent"
    );
    assert_eq!(audit_lines(&config)[0]["decision"], "allow");
    handle.abort();
}

#[tokio::test]
async fn a_grant_without_destructive_consent_says_how_to_mint_one() {
    let (server, config, _dir) = fixture("console-destructive-refused");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 13,
            "mcp": write_call(105, "unconsented.txt"),
            "grant": grant_allowing(
                &["files.write"],
                now_ms() as u64 + 60_000,
                false,
            ),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 13);
    assert_eq!(
        reply["error"]["error"]["code"], -32002,
        "an unconsented destructive call asks, it is not a grant-scope denial: {reply}"
    );
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("allow_destructive")),
        "the refusal names the fix: {reply}"
    );
    assert!(
        !config.files_root.join("unconsented.txt").exists(),
        "a destructive call without consent must not touch the filesystem"
    );
    let lines = audit_lines(&config);
    assert_eq!(lines[0]["decision"], "ask");
    assert_eq!(lines[1]["error_kind"], "approval_required");
    handle.abort();
}

#[tokio::test]
async fn a_destructive_flag_tampered_after_signing_is_refused() {
    let (server, config, _dir) = fixture("console-destructive-tampered");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    let mut envelope = grant_allowing(&["files.write"], now_ms() as u64 + 60_000, true);
    envelope.grant.allow_destructive = false;
    send_frame(
        &mut connection.socket,
        json!({
            "id": 14,
            "mcp": write_call(106, "tampered.txt"),
            "grant": envelope,
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 14);
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("signature")),
        "{reply}"
    );
    assert!(
        !config.files_root.join("tampered.txt").exists(),
        "a grant whose flag was altered is not a grant"
    );
    handle.abort();
}

#[tokio::test]
async fn an_expired_grant_is_refused() {
    let (server, config, _dir) = fixture("console-expired");
    fs::write(config.files_root.join("notes.txt"), "too late").expect("the fixture is written");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
        &mut connection.socket,
        json!({
            "id": 9,
            "mcp": read_call(101, "notes.txt"),
            "grant": grant(&["files.read"], now_ms() as u64 - 10 * 60 * 1_000),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 9);
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("expired")),
        "{reply}"
    );
    assert_eq!(audit_lines(&config)[0]["decision"], "deny");
    handle.abort();
}

/// C4-5: on one channel a control fact is applied before a later call frame is even
/// dispatched, so a call can never be admitted against the pin the fact just moved.
///
/// The std pin lock is held across awaits on purpose: it serialises the tests that touch the
/// process-global pin, and this test's runtime is current-thread, so no other task on this
/// thread can deadlock on it.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn the_control_fact_is_applied_before_a_later_call_frame() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let (server, config, _dir) = fixture("console-control-order");
    fs::write(config.files_root.join("notes.txt"), "ordered").expect("the fixture is written");
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    let signer = signing();
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signer.verifying_key()),
    );
    let mut connection = console.next().await;

    // The first outbound frame on join is the device's status advert, which offers control.
    let advert = next_wire_frame(&mut connection.socket).await;
    assert_eq!(advert["features"]["control_state"], 1, "{advert}");

    // The fact raises the pin from 3 to 5; the call that follows names epoch 4. In order the
    // call is stale; raced against the fact it would be admitted against the old floor.
    send_frame(
        &mut connection.socket,
        serde_json::to_value(control_frame(5, &signer)).expect("the control frame is JSON"),
    )
    .await;
    send_frame(
        &mut connection.socket,
        json!({
            "id": 9,
            "mcp": read_call(101, "notes.txt"),
            "grant": grant_at_epoch(&["files.read"], now_ms() as u64 + 60_000, 4),
        }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 9, "{reply}");
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("epoch")),
        "the call is refused as stale after the fact raised the pin: {reply}"
    );
    handle.abort();
}

#[tokio::test]
async fn a_grant_for_another_device_is_refused() {
    let (server, config, _dir) = fixture("console-device-mismatch");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    let mut wrong = grant(&["files.read"], now_ms() as u64 + 60_000);
    wrong.grant.device_id = "cd".repeat(32);
    let wrong = signed_by(&signing(), wrong.grant);
    send_frame(
        &mut connection.socket,
        json!({ "id": 10, "mcp": read_call(102, "notes.txt"), "grant": wrong }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 10);
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("different device")),
        "{reply}"
    );
    assert_eq!(audit_lines(&config)[0]["decision"], "deny");
    handle.abort();
}

#[tokio::test]
async fn a_grant_signed_by_another_key_is_refused() {
    let (server, config, _dir) = fixture("console-bad-signature");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    let other = SigningKey::from_bytes(&[0x77; 32]);
    let bad = signed_by(
        &other,
        Grant {
            device_id: device_id(),
            tools: vec!["files.read".to_owned()],
            expires_at_ms: now_ms() as u64 + 60_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        },
    );
    send_frame(
        &mut connection.socket,
        json!({ "id": 11, "mcp": read_call(103, "notes.txt"), "grant": bad }),
    )
    .await;

    let reply = next_frame(&mut connection.socket).await;
    assert_eq!(reply["id"], 11);
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("signature")),
        "{reply}"
    );
    assert_eq!(audit_lines(&config)[0]["decision"], "deny");
    handle.abort();
}

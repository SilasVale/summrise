use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[test]
fn the_pty_registry_writes_its_state_rows_under_the_audits_lock() {
    let dir = TempDir::new("mcp-pty-lock");
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    let config = Config {
        install,
        data,
        port: 0,
        token_file: dir.join("token"),
        files_root,
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };

    let server = DeviceServer::new(&config, terminal::Limits::default());

    assert!(
        server
            .terminal
            .shares_state_lock(&server.audit.write_lock()),
        "create/close must serialize state.sessions with the audit's lines"
    );
}
#[tokio::test]
async fn a_call_appends_a_begin_line_before_its_end_line() {
    let device = start("mcp-audit-one").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    // Neither the handshake nor the listing is a tool call: the log records calls only.
    let _ = client.request("tools/list", json!({})).await;

    let message = client
        .call(
            "files.write",
            json!({ "path": "audit.txt", "content": "x" }),
        )
        .await;
    assert_eq!(message["result"]["isError"], false, "{message}");

    let lines = audit_lines(&device);
    // The harness begins a device-scope transaction through the tool surface, so the file
    // holds that pair too; the assertion is about the call this test made.
    let begin = audit_half(&lines, "files.write", "begin");
    assert_eq!(begin["decision"], "allow");
    assert!(
        begin["ok"].is_null(),
        "the authorization line carries no outcome yet: {begin:?}"
    );
    assert!(
        begin["ts_ms"].as_i64().is_some_and(|ts| ts > 0),
        "the line carries the device's clock: {begin:?}"
    );

    let end = audit_half(&lines, "files.write", "end");
    assert_eq!(end["event"], "end");
    assert_eq!(end["ok"], true);
    assert!(
        end.get("error_kind").is_none(),
        "a successful call has no error kind: {end:?}"
    );
    assert_eq!(begin["id"], end["id"], "the two lines name one call");
    assert!(
        end["ts_ms"].as_i64() >= begin["ts_ms"].as_i64(),
        "the end cannot precede the begin: {lines:?}"
    );
}
/// The `call` join key is additive: `begin` keeps writing the exact legacy line and
/// `begin_traced` differs by that one optional field and nothing else.
#[tokio::test]
async fn a_begin_call_key_is_additive_and_backward_compatible() {
    let dir = TempDir::new("mcp-begin-call-key");
    let audit = super::super::Audit::new(&dir.join("data"));
    assert!(
        audit
            .begin(
                1,
                100,
                "state.get",
                "allow",
                Arrival::Loopback,
                None,
                None,
                None,
                None,
                false
            )
            .await
    );
    assert!(
        audit
            .begin_traced(
                2,
                200,
                "state.get",
                "allow",
                Arrival::Loopback,
                None,
                None,
                None,
                None,
                Some("call-2"),
                false,
            )
            .await
    );
    let raw = fs::read_to_string(dir.join("data").join("events.jsonl"))
        .expect("both begin lines are on disk");
    let lines: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
        .collect();
    assert_eq!(lines.len(), 2);
    let legacy = &lines[0];
    assert!(
        legacy.get("call").is_none(),
        "legacy line has no new key: {legacy}"
    );
    let traced = &lines[1];
    assert_eq!(traced["call"], json!("call-2"));
    let mut without_call = traced.clone();
    without_call
        .as_object_mut()
        .expect("a line is an object")
        .remove("call");
    let mut expected = legacy.clone();
    expected["id"] = json!(2);
    expected["ts_ms"] = json!(200);
    assert_eq!(
        without_call, expected,
        "the traced line differs only by `call`"
    );
}
/// The MCP dispatch stamps the same per-call key the journal pair carries onto its begin line.
#[tokio::test]
async fn a_dispatch_begin_carries_its_call_key() {
    let device = start("mcp-audit-call-key").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let message = client.call("state.get", json!({})).await;
    assert!(message.get("error").is_none(), "{message}");
    let lines = audit_lines(&device);
    let begin = audit_half(&lines, "state.get", "begin");
    let call = begin["call"]
        .as_str()
        .expect("the dispatch wrote a call key");
    assert!(!call.is_empty(), "the join key is never blank: {begin:?}");
}
#[tokio::test]
async fn every_audit_line_names_the_transport_the_call_arrived_on() {
    let device = start("mcp-audit-transport").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let message = client.call("state.get", json!({})).await;
    assert!(message.get("error").is_none(), "{message}");

    let lines = audit_lines(&device);
    assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
    for line in &lines {
        assert_eq!(
            line["transport"], "loopback",
            "a line that does not say how the call arrived cannot be read back: {lines:?}"
        );
        assert!(
            line.get("peer").is_none(),
            "the loopback owner is not a mesh peer: {lines:?}"
        );
    }
}
#[tokio::test]
async fn a_denied_call_is_audited_with_ok_false_and_no_detail() {
    let device = start("mcp-audit-denied").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // The hard contract needs a running task for work calls; begin one through the same door.
    // The pre-release `terminal.pty.*` names are deliberately not aliases: calling one is an
    // unknown tool, and that refusal is what this audit test records.
    let begun = client
        .call("task.begin", json!({ "title": "unknown tool audit" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let message = client.call("terminal.pty.create", json!({})).await;
    assert!(message.get("error").is_some(), "{message}");

    let lines = audit_lines(&device);
    let rows: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "terminal.pty.create")
        .collect();
    assert_eq!(
        rows.len(),
        2,
        "a refused call is still a begin and an end: {rows:?}"
    );
    assert_eq!(rows[0]["event"], "begin");
    assert_eq!(rows[0]["tool"], "terminal.pty.create");
    assert_eq!(rows[0]["decision"], "deny");
    assert_eq!(rows[0]["ok"], Value::Null);
    assert_eq!(rows[1]["event"], "end");
    assert_eq!(rows[1]["ok"], false);
    assert_eq!(
        rows[1]["error_kind"], "unknown_tool",
        "the reason is a closed kind, not a message: {rows:?}"
    );
    assert!(
        rows[1].get("detail").is_none(),
        "the audit does not carry a message or an argument: {rows:?}"
    );
}
#[tokio::test]
async fn a_refused_call_is_audited_as_refused() {
    let device = start("mcp-read-cap").await;
    let path = device.config.files_root.join("huge.bin");
    fs::File::create(&path)
        .expect("the sparse fixture is creatable")
        .set_len((MAX_FILE_BYTES + 1) as u64)
        .expect("the sparse length is settable");
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let message = client
        .call("files.read", json!({ "path": "huge.bin" }))
        .await;

    assert!(message.get("error").is_none(), "the tool ran: {message}");
    assert_eq!(message["result"]["isError"], true, "{message}");
    assert!(
        text_of(&message).contains("cap"),
        "the refusal names the cap: {message}"
    );

    let lines = audit_lines(&device);
    // The harness's own `txn.begin` pair is in the file; the failed read is this test's call.
    let begin = audit_half(&lines, "files.read", "begin");
    assert_eq!(begin["decision"], "allow");
    let end = audit_half(&lines, "files.read", "end");
    assert_eq!(end["ok"], false, "a refused read is a failed call");
    assert_eq!(end["error_kind"], "refused");
}
#[tokio::test]
async fn the_audit_never_records_an_argument_value() {
    let device = start("mcp-audit-no-echo").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // The review's probe: a wrongly-typed value used to appear in serde's error message, which
    // the old audit stored as `detail`. The value is a sentinel, not a secret.
    let message = client
        .call(
            "memory.search",
            json!({ "query": "x", "limit": "SENTINELVALUE" }),
        )
        .await;
    assert_eq!(message["error"]["code"], -32602, "{message}");
    assert!(
        !message.to_string().contains("SENTINELVALUE"),
        "the response names the schema failure, not the value: {message}"
    );

    let raw = fs::read_to_string(device.config.data.join("events.jsonl"))
        .expect("the audit file is readable");
    assert!(
        !raw.contains("SENTINELVALUE"),
        "the audit line records the error kind, not the argument: {raw}"
    );
    let lines = audit_lines(&device);
    let end = audit_half(&lines, "memory.search", "end");
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "arguments");
}
#[test]
fn other_file_tools_keep_their_arguments_out_of_the_audit() {
    let args = serde_json::json!({ "path": "src/app.rs", "content": "payload" });
    for tool in ["files.read", "files.list", "files.mkdir"] {
        assert_eq!(
            super::super::summarize_args(tool, args.as_object().expect("object")),
            None,
            "{tool} is not a write and keeps its arguments out of the audit"
        );
    }
}
#[tokio::test]
async fn reaper_audit_failure_does_not_prevent_idle_cleanup() {
    let dir = TempDir::new("txn-reaper-audit-blocked");
    fs::write(dir.join("blocked"), b"a file, not a directory").expect("the audit path is blocked");
    let audit = Arc::new(super::super::Audit::new(&dir.join("blocked")));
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

    let ended = txns.get(txn.id()).expect("the record is retained");
    assert_eq!(ended.state(), TxnState::Aborted);
    assert_eq!(
        ended.reason(),
        Some("the transaction was idle for 24 hours")
    );
    assert_eq!(
        txns.working_count(),
        0,
        "the slot is freed despite audit failure"
    );
}
#[cfg(unix)]
#[tokio::test]
async fn a_runs_command_is_audited_with_its_outcome() {
    let device = start("mcp-audit-command").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let message = client
        .call("runs.exec", json!({ "command": "echo", "args": ["hello"] }))
        .await;
    assert!(message.get("result").is_some(), "{message}");

    let lines = audit_lines(&device);
    let begin = audit_half(&lines, "runs.exec", "begin");
    let args = begin["args"].as_str().expect("the command is summarized");
    assert_eq!(
        args, "command=echo",
        "the command an operator can read: {args}"
    );

    let end = audit_half(&lines, "runs.exec", "end");
    assert_eq!(end["outcome"], "exit 0", "the end names its outcome: {end}");
}
#[tokio::test]
async fn a_begin_line_survives_a_call_that_never_wrote_its_end() {
    let dir = TempDir::new("audit-begin-only");
    let audit = super::super::Audit::new(&dir.join("data"));

    audit
        .begin(
            7,
            123,
            "files.write",
            "allow",
            Arrival::Loopback,
            None,
            None,
            None,
            None,
            false,
        )
        .await;

    // This is the crash/session-close window: the side effect may have happened, and the only
    // surviving line is the authorization line. It must be there, on its own.
    let raw = fs::read_to_string(dir.join("data").join("events.jsonl"))
        .expect("the begin line is on disk");
    let line: Value = serde_json::from_str(raw.trim()).expect("the line is JSON");
    assert_eq!(line["id"], 7);
    assert_eq!(line["event"], "begin");
    assert_eq!(line["tool"], "files.write");
    assert_eq!(line["decision"], "allow");
    // A call with no transaction does not carry the key at all: the audit omits the field when
    // there is nothing to group under, and `line["txn"]` reads as null either way.
    assert!(
        line.as_object()
            .is_some_and(|line| !line.contains_key("txn")),
        "a call with no transaction carries no txn field: {line}"
    );
    assert!(
        line["txn"].is_null(),
        "no transaction fired this call: {line}"
    );
}
#[tokio::test]
async fn an_unwritable_audit_returns_false_for_begin() {
    let dir = TempDir::new("audit-unwritable");
    fs::write(dir.join("blocked"), b"a file, not a directory").expect("the blocking file");
    let audit = super::super::Audit::new(&dir.join("blocked"));

    assert!(
        !audit
            .begin(
                1,
                1,
                "files.write",
                "allow",
                Arrival::Loopback,
                None,
                None,
                None,
                None,
                false,
            )
            .await,
        "the caller must be able to refuse the call when its authorization line cannot be written"
    );
}
#[tokio::test]
async fn the_audit_rotates_once_at_its_cap_and_replaces_the_previous_generation() {
    let dir = TempDir::new("audit-rotation");
    let audit = super::super::Audit::with_cap(dir.join("events.jsonl"), 400);

    for id in 1..=40 {
        audit
            .begin(
                id,
                id as i64,
                "files.read",
                "allow",
                Arrival::Loopback,
                None,
                None,
                None,
                None,
                false,
            )
            .await;
        audit
            .end(
                id,
                id as i64,
                true,
                None,
                Arrival::Loopback,
                None,
                None,
                None,
                None,
                None,
            )
            .await;
    }

    let current =
        fs::read_to_string(dir.join("events.jsonl")).expect("the current audit file exists");
    let rotated =
        fs::read_to_string(dir.join("events.1.jsonl")).expect("the rotated audit file exists");

    assert!(
        current.contains("\"id\":40"),
        "the newest line stays in the current file"
    );
    assert!(
        !rotated.contains("\"id\":1"),
        "the first generation was replaced by a later rotation, not accumulated: {rotated}"
    );
    assert!(
        current.lines().count() < 40 && rotated.lines().count() < 40,
        "neither file holds the whole history: {current:?} / {rotated:?}"
    );
    for line in current.lines().chain(rotated.lines()) {
        serde_json::from_str::<Value>(line).expect("every audit line is JSON");
    }
}
#[tokio::test]
async fn the_audit_row_carries_the_purpose_and_the_state_so_an_orphan_group_survives() {
    let (server, config, _dir) = console_server("mcp-gate-orphan");
    let id = json_of(&legacy_call(&server, "terminal.create", json!({ "kind": "pty" })).await)
        ["id"]
        .as_str()
        .expect("a session id")
        .to_owned();
    let purpose = "leave a header the orphan group can read";
    let txn = txn_id_of(
        &legacy_call(
            &server,
            "txn.begin",
            json!({ "session": id, "purpose": purpose }),
        )
        .await,
    );
    let _ = legacy_call(&server, "txn.commit", json!({ "txn": txn })).await;

    let lines = audit_lines_of(&config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "txn.begin" && line["event"] == "begin")
        .expect("the begin row");
    let begin_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the begin row's end");
    assert_eq!(
        begin["args"],
        json!(format!("purpose={purpose}")),
        "the purpose is on the row, so a group can name itself after a restart: {begin}"
    );
    assert_eq!(
        begin_end["txn"],
        json!(txn),
        "the begin's end line carries the id it minted: {begin_end}"
    );
    assert_eq!(begin_end["outcome"], "started", "{begin_end}");

    let commit_begin = lines
        .iter()
        .find(|line| line["tool"] == "txn.commit" && line["event"] == "begin")
        .expect("the commit row");
    assert_eq!(
        commit_begin["txn"],
        json!(txn),
        "the commit row is grouped under the transaction it ended: {commit_begin}"
    );
    let commit_end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == commit_begin["id"])
        .expect("the commit row's end");
    assert_eq!(
        commit_end["outcome"], "committed",
        "the declaration's end is on the row: {commit_end}"
    );
    assert_eq!(commit_end["txn"], json!(txn), "{commit_end}");
}

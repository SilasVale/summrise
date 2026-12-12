//! client tokens, transactions and token audit lines.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, answer_already_open, answer_begin,
    answer_refused, answer_tool, audit_lines, audit_text, authenticate_on, connected_device,
    delete, denial_lines, expect_begin, expect_call, frame_arguments, frame_tool, frame_txn,
    from_peer, get, next_json, next_json_raw, open_events, ping_request, post_json,
    post_json_bearer, post_standard, post_token, read_until, send, send_with_headers, signing_key,
    standard_request, tool_result, tools_call_answer, DeviceSocket, Fixture, TestServer, START_MS,
};
use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use std::net::Ipv4Addr;
use std::time::Duration;

/// The device must receive nothing further in a short window: a path that ends its work once.
async fn expect_no_more(socket: &mut DeviceSocket) {
    let extra = tokio::time::timeout(Duration::from_millis(150), next_json_raw(socket)).await;
    assert!(extra.is_err(), "nothing further is sent: {extra:?}");
}

/// The device's answer with MCP's structured output beside its text: the page reads
/// `result.structuredContent` for the id a begin minted and the receipt a commit returned.
fn with_structured(mut answer: Value, structured: Value) -> Value {
    answer["result"]["structuredContent"] = structured;
    answer
}

/// A token request reaches the device as a grant with exactly the token's tools and consent, a
/// sixty-second life and the console's signature — the device verifies it as any grant.
#[tokio::test]
async fn a_token_mints_a_sixty_second_grant_with_the_tokens_tools_and_consent() {
    let fixture = Fixture::new("token-mint");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb1)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read", "memory.search"],
            true,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let request = json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let token = &frame["token"];
        assert!(
            token["token_id"].as_str().is_some(),
            "the frame carries a token scope"
        );
        assert_eq!(token["device_id"], json!(device_id));
        assert_eq!(
            token["scopes"],
            json!(["files.read", "memory.search"]),
            "the scope names exactly the token's tools"
        );
        assert_eq!(
            token["allow_destructive"],
            json!(true),
            "the consent is the token's, not the caller's"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 11, "result": { "tools": [
                { "name": "files.read", "description": "read" },
                { "name": "files.write", "description": "write" },
            ]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["tools"],
        json!([{ "name": "files.read", "description": "read" }]),
        "the device's list is filtered to the token's tools: {body}"
    );
}

/// The token's tools are the grant's tools: a call outside them never reaches the device.
#[tokio::test]
async fn a_tool_outside_the_token_never_reaches_the_device() {
    let fixture = Fixture::new("token-tool-denied");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "reader", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let request = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "name": "files.write", "arguments": { "path": "denied.txt" } },
    });
    let (status, body) = send(fixture.app(), post_token(&device_id, &token, request)).await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(frame.is_err(), "a refused call must not reach the device");
    assert!(
        audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("denied")
                && line["tool"] == json!("files.write")
                && line["detail"] == json!("tool_not_permitted")),
        "the refusal is audited"
    );
}

/// **THE CONTROL PLANE IS NEVER WITHHELD.** A token minted before `txn.*` existed names only a
/// capability; it can still begin, work and commit through the console, because the gate groups
/// work and a record cannot be asked to name what did not exist when it was minted.
#[tokio::test]
async fn an_old_shaped_token_begins_works_and_commits_through_the_console() {
    let fixture = Fixture::new("old-token-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "dsh-old", &["files.write"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let begin = json!({ "jsonrpc": "2.0", "id": 21, "method": "tools/call",
        "params": { "name": "txn.begin", "arguments": { "purpose": "a record that predates txn" } } });
    let http = send(fixture.app(), post_token(&device_id, &token, begin));
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("txn.begin"), "{frame}");
        assert_eq!(
            frame_arguments(&frame)["purpose"],
            json!("a record that predates txn"),
            "{frame}"
        );
        assert_eq!(
            frame["token"]["scopes"],
            json!(["files.write"]),
            "the frame carries the old record's list"
        );
        assert!(
            frame["token"].get("v").is_none(),
            "a token frame is the legacy shape: a 2.0.47 device reads it unchanged: {frame}"
        );
        answer(
            &mut device,
            &frame,
            with_structured(
                tools_call_answer(
                    frame["id"].clone(),
                    &json!({ "txn": "txn-old", "started_at_ms": START_MS }).to_string(),
                    false,
                ),
                json!({ "txn": "txn-old", "started_at_ms": START_MS }),
            ),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(
        status,
        StatusCode::OK,
        "the control plane reaches the device: {body}"
    );
    assert_eq!(
        body["result"]["structuredContent"]["txn"], "txn-old",
        "{body}"
    );

    // The capability the record does name still works, forwarded as before: the control plane is
    // not a licence to reach anything else.
    let work = json!({ "jsonrpc": "2.0", "id": 22, "method": "tools/call",
        "params": { "name": "files.write", "arguments": { "path": "old.txt", "content": "ok" } } });
    let http = send(fixture.app(), post_token(&device_id, &token, work));
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("files.write"), "{frame}");
        answer_tool(&mut device, &frame, json!({ "path": "old.txt" })).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(false), "{body}");

    let commit = json!({ "jsonrpc": "2.0", "id": 23, "method": "tools/call",
        "params": { "name": "txn.commit", "arguments": { "txn": "txn-old" } } });
    let http = send(fixture.app(), post_token(&device_id, &token, commit));
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("txn.commit"), "{frame}");
        assert_eq!(frame_arguments(&frame)["txn"], json!("txn-old"), "{frame}");
        let receipt = json!({ "txn": "txn-old", "state": "committed",
            "observed": { "calls": 1, "failures": 0, "refusals": 0, "duration_ms": 5 } });
        answer(
            &mut device,
            &frame,
            with_structured(
                tools_call_answer(frame["id"].clone(), &receipt.to_string(), false),
                receipt,
            ),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["structuredContent"]["state"], "committed",
        "{body}"
    );
}

/// A revoked record is not a credential: it cannot begin a transaction either.
#[tokio::test]
async fn a_revoked_token_cannot_begin_a_transaction() {
    let fixture = Fixture::new("revoked-token-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb9)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "dsh-revoked", &["files.write"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let id = created["id"].as_str().expect("an id").to_owned();
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/tokens/{id}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let begin = json!({ "jsonrpc": "2.0", "id": 31, "method": "tools/call",
        "params": { "name": "txn.begin", "arguments": { "purpose": "revoked" } } });
    let (status, body) = send(fixture.app(), post_token(&device_id, &token, begin)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"), "{body}");
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(
        frame.is_err(),
        "a revoked record must not reach the device: {frame:?}"
    );
}

/// **A CLIENT'S BARE `runs.exec` NEEDS NO SESSION OR TXN (MCP P2).** The console opens one session
/// and one session-bound transaction under the caller's grant, tags the call with it, commits it,
/// and hands both ids back in the result. A failed run aborts the record and closes the session; an
/// explicit txn opens nothing; a record already holding the caller's slot is a clear refusal, and
/// the console never aborts work it did not begin.
#[tokio::test]
async fn a_bare_runs_exec_rides_an_implicit_session_bound_transaction() {
    let fixture = Fixture::new("runs-exec-one-shot");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbb)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "dsh-one-shot",
            &["runs.exec", "terminal.create"],
            true,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let exec = |id: u64, arguments: Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": "runs.exec", "arguments": arguments } })
    };
    // 1. Success: create -> begin{session} -> tagged exec -> one commit, and the ids come back.
    let http = send(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            exec(41, json!({ "command": "hostname" })),
        ),
    );
    let device_side = async {
        let create = expect_call(&mut device, "terminal.create").await;
        assert_eq!(frame_arguments(&create)["kind"], json!("pty"), "{create}");
        answer_tool(
            &mut device,
            &create,
            json!({ "id": "session-41", "kind": "pty" }),
        )
        .await;

        let (begin, purpose) = expect_begin(&mut device).await;
        assert_eq!(
            frame_arguments(&begin)["session"],
            json!("session-41"),
            "the implicit transaction is session-bound: {begin}"
        );
        assert!(
            purpose.contains("runs.exec"),
            "the purpose says what it is for: {purpose}"
        );
        answer_begin(&mut device, &begin, "txn-41").await;

        let run = expect_call(&mut device, "runs.exec").await;
        assert_eq!(frame_txn(&run), Some("txn-41"), "{run}");
        answer_tool(
            &mut device,
            &run,
            json!({ "id": "run-41", "exit_code": 0, "timed_out": false, "duration_ms": 1 }),
        )
        .await;

        let commit = expect_call(&mut device, "txn.commit").await;
        assert_eq!(frame_arguments(&commit)["txn"], json!("txn-41"), "{commit}");
        answer_tool(
            &mut device,
            &commit,
            json!({ "txn": "txn-41", "state": "committed" }),
        )
        .await;
        // One commit, not two: the success path ends the record exactly once.
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    let run_body: Value = serde_json::from_str(
        body["result"]["content"][0]["text"]
            .as_str()
            .expect("the run's text"),
    )
    .expect("the run's JSON");
    assert_eq!(run_body["txn"], json!("txn-41"), "{body}");
    assert_eq!(run_body["session"], json!("session-41"), "{body}");
    assert_eq!(run_body["auto"], json!(true), "{body}");
    assert_eq!(run_body["id"], json!("run-41"), "the run's facts are kept");

    // 2. Failure: the run refuses, so the record is aborted and its session closed, never committed.
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, exec(42, json!({ "command": "false" }))),
    );
    let device_side = async {
        let create = expect_call(&mut device, "terminal.create").await;
        answer_tool(
            &mut device,
            &create,
            json!({ "id": "session-42", "kind": "pty" }),
        )
        .await;
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-42").await;

        let run = expect_call(&mut device, "runs.exec").await;
        assert_eq!(frame_txn(&run), Some("txn-42"), "{run}");
        answer_refused(&mut device, &run, "runs.exec: the command failed").await;

        let abort = expect_call(&mut device, "txn.abort").await;
        assert_eq!(frame_arguments(&abort)["txn"], json!("txn-42"), "{abort}");
        answer_tool(
            &mut device,
            &abort,
            json!({ "txn": "txn-42", "state": "aborted" }),
        )
        .await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(
            frame_arguments(&close)["id"],
            json!("session-42"),
            "the session is closed with the record: {close}"
        );
        answer_tool(&mut device, &close, json!({ "id": "session-42" })).await;
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(true), "{body}");

    // 3. An explicit txn keeps today's behavior exactly: the frame is forwarded, nothing opens.
    let http = send(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            exec(43, json!({ "command": "hostname", "txn": "txn-explicit" })),
        ),
    );
    let device_side = async {
        let run = expect_call(&mut device, "runs.exec").await;
        assert_eq!(frame_txn(&run), Some("txn-explicit"), "{run}");
        answer_tool(&mut device, &run, json!({ "id": "run-43", "exit_code": 0 })).await;
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| !text.contains("\"auto\"")),
        "an explicit call is not decorated: {body}"
    );

    // 4. The caller's slot is already held (two working records can do this): the device's refusal
    // is the answer, the session is closed again, and the open record is left alone.
    let http = send(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            exec(44, json!({ "command": "hostname" })),
        ),
    );
    let device_side = async {
        let create = expect_call(&mut device, "terminal.create").await;
        answer_tool(
            &mut device,
            &create,
            json!({ "id": "session-44", "kind": "pty" }),
        )
        .await;
        let (begin, _) = expect_begin(&mut device).await;
        answer_already_open(&mut device, &begin, "txn-held", "someone else's purpose").await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(
            frame_arguments(&close)["id"],
            json!("session-44"),
            "{close}"
        );
        answer_tool(&mut device, &close, json!({ "id": "session-44" })).await;
        // No abort: the record is not this call's to end.
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["error"], json!("transaction_unavailable"), "{body}");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("txn_already_open")),
        "the device's own sentence is the refusal: {body}"
    );
}

/// A made-up token is refused before the control plane is considered.
#[tokio::test]
async fn an_unknown_token_cannot_begin_a_transaction() {
    let fixture = Fixture::new("unknown-token-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xba)).await;
    let unknown = format!("srm_{}", "11".repeat(32));
    let begin = json!({ "jsonrpc": "2.0", "id": 32, "method": "tools/call",
        "params": { "name": "txn.begin", "arguments": { "purpose": "unknown" } } });
    let (status, body) = send(fixture.app(), post_token(&device_id, &unknown, begin)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"), "{body}");
    assert!(
        denial_lines(&fixture)
            .iter()
            .any(|line| line["detail"] == json!("unknown_api_token")),
        "the refusal names the credential, not the tool"
    );
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(
        frame.is_err(),
        "an unissued record must not reach the device: {frame:?}"
    );
}

/// **THE TOOLS/LIST CONTRACT NAMES THE CONTROL PLANE.** A record that predates `txn.*` is shown
/// the three verbs its client must call to group work, and nothing else it was not granted.
#[tokio::test]
async fn a_tokens_tool_list_names_the_transaction_tools() {
    let fixture = Fixture::new("token-tool-list-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbb)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "reader", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let request = json!({ "jsonrpc": "2.0", "id": 41, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, request.clone()),
    );
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame["mcp"], request, "{frame}");
        assert_eq!(
            frame["token"]["scopes"],
            json!(["files.read"]),
            "the device is asked with the record's own list"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 41, "result": { "tools": [
                { "name": "files.read", "description": "read" },
                { "name": "files.write", "description": "write" },
                { "name": "txn.begin", "description": "begin" },
                { "name": "txn.commit", "description": "commit" },
                { "name": "txn.abort", "description": "abort" },
            ]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .expect("a tools array")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name"))
        .collect();
    assert_eq!(
        names,
        ["files.read", "txn.begin", "txn.commit", "txn.abort"],
        "the list names the record's tool and the control plane: {body}"
    );
    assert!(
        !names.contains(&"files.write"),
        "a capability the record does not name stays withheld: {body}"
    );
}

/// A token-authenticated call is attributed to the record — the id, never the secret — and moves the
/// token's last use, which the operator's list shows.
#[tokio::test]
async fn a_token_call_moves_last_used_and_names_the_token_in_the_audit() {
    let fixture = Fixture::new("token-last-used");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb6)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read", "memory.search"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();
    let id = created["id"].as_str().expect("an id").to_owned();

    fixture.advance_ms(5_000);
    let listed_at = fixture.now_ms();
    let list_request = json!({ "jsonrpc": "2.0", "id": 21, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, list_request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], list_request);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 21, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list[0]["last_used_ms"],
        json!(listed_at),
        "the list shows when the token was used: {list}"
    );

    // A tools/call carries the tool as well as the token.
    fixture.advance_ms(1_000);
    let call_at = fixture.now_ms();
    let call = json!({
        "jsonrpc": "2.0",
        "id": 22,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, call.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], call);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 22, "result": { "content": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let lines = audit_lines(&fixture);
    let mcp: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("mcp"))
        .collect();
    assert_eq!(mcp.len(), 2, "one line per call: {lines:?}");
    assert_eq!(
        mcp[0]["token_id"],
        json!(id),
        "the tools/list line names the token: {}",
        mcp[0]
    );
    assert!(
        mcp[0].get("tool").is_none(),
        "tools/list names no tool: {}",
        mcp[0]
    );
    assert_eq!(
        mcp[1]["token_id"],
        json!(id),
        "the tools/call line names the token too: {}",
        mcp[1]
    );
    assert_eq!(mcp[1]["tool"], json!("files.read"));

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(
        list[0]["last_used_ms"],
        json!(call_at),
        "a second call moves the use even inside the save window: {list}"
    );

    let audit = audit_text(&fixture);
    assert!(
        !audit.contains("srm_") && !audit.contains(&plaintext),
        "the audit must never carry the secret: {audit}"
    );
}

/// A grant-authenticated call has no token record to name, so its audit line carries no token_id.
#[tokio::test]
async fn a_grant_call_has_no_token_id() {
    let fixture = Fixture::new("grant-no-token-id");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb7)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let lines = audit_lines(&fixture);
    let mcp = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert!(
        mcp.get("token_id").is_none(),
        "a grant has no token record to name: {mcp}"
    );
}

/// A grant on the standard route is a client's call with no token record. `token_id` cannot tell a
/// client from the console — the operator's own `/mcp` carries none either — so the caller is a
/// separate fact, and this is the case that proves it.
#[tokio::test]
async fn a_grant_authenticated_call_is_still_a_client() {
    let fixture = Fixture::new("grant-caller");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert!(
        line.get("token_id").is_none(),
        "a grant has no token record to name: {line}"
    );
    assert_eq!(
        line["caller"],
        json!("client"),
        "the audience is the route, not the credential's token record: {line}"
    );
}

/// The console's own page calls `/mcp` on the operator session. That call is the console's, not the
/// AI's, and both the line and the live event say so.
#[tokio::test]
async fn a_console_call_names_the_console_on_its_line_and_event() {
    let fixture = Fixture::new("caller-console");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb9)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.list", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": [] }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "\"caller\":\"console\"").await;
    assert!(
        seen.contains("\"caller\":\"console\""),
        "the live event names the console: {seen}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert_eq!(line["caller"], json!("console"), "{line}");
}

/// An AI client's call through `/mcp/:id` is the client's, on the line and on the event.
#[tokio::test]
async fn a_client_call_names_the_client_on_its_line_and_event() {
    let fixture = Fixture::new("caller-client");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xba)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    read_until(&mut socket, &mut seen, "\"caller\":\"client\"").await;
    assert!(
        seen.contains("\"caller\":\"client\""),
        "the live event names the client: {seen}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert_eq!(line["caller"], json!("client"), "{line}");
}

/// The live event names the token record that made a client's call, not only the line read back from
/// `/audit`: the newest rows are the live ones, so a tokenless event would hide the token behind the
/// call exactly where the page looks first.
#[tokio::test]
async fn a_token_call_publishes_its_token_on_the_live_event() {
    let fixture = Fixture::new("token-live-event");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xc3)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token_id = created["id"]
        .as_str()
        .expect("the token's record id")
        .to_owned();
    let plaintext = created["token"].as_str().expect("the token").to_owned();

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let needle = format!("\"token_id\":\"{token_id}\"");
    read_until(&mut socket, &mut seen, &needle).await;
    assert!(
        seen.contains(&needle),
        "the live event carries the token record that made the call: {seen}"
    );
    assert!(
        seen.contains("\"caller\":\"client\""),
        "the event still names the audience: {seen}"
    );
}

/// The operator's own `/mcp` call has no token record, and the live event must not invent one: a
/// `token_id` on a console row would name a credential that did not make the call.
#[tokio::test]
async fn a_console_call_publishes_no_token_on_the_live_event() {
    let fixture = Fixture::new("console-live-event");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xc4)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.list", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": [] }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "\"caller\":\"console\"").await;
    assert!(
        seen.contains("\"caller\":\"console\""),
        "the live event names the console: {seen}"
    );
    assert!(
        !seen.contains("\"token_id\""),
        "the console's own call carries no token record: {seen}"
    );
}

/// An unknown token, a revoked one and one used against another device are all 401; the live
/// mismatch names the door it opens (the caller proved that credential), while an unknown or
/// withdrawn one stays bare. The denial log keeps the difference, and none of them can rotate the
/// audit.
#[tokio::test]
async fn an_unknown_revoked_or_mismatched_token_is_unauthorized() {
    let fixture = Fixture::new("token-unauthorized");
    let (device_a, _token_a) = fixture.register(&signing_key(0xb3)).await;
    let (device_b, _token_b) = fixture.register(&signing_key(0xb4)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_a, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let id = created["id"].as_str().expect("an id").to_owned();

    let (status, body) = send(fixture.app(), post_token(&device_b, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    let door = format!("/mcp/{}…", &device_a[..12]);
    let message = body["message"]
        .as_str()
        .expect("the live token's refusal names the door it opens");
    assert!(
        message.contains(&door),
        "the 401 named {message:?}, not the token's own door {door:?}"
    );
    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list[0].get("last_used_ms").is_none(),
        "a foreign-device attempt is not a use: {list}"
    );

    let unknown = format!("srm_{}", "00".repeat(32));
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_token(&device_a, &unknown, ping_request()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\""),
        "an unissued bearer gets the challenge, not a bare 401"
    );
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("not one this console issued, or it was revoked"),
        "{body}"
    );

    let (status, _) = send(
        fixture.app(),
        delete(&format!("/tokens/{id}"), Some(&session)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the operator revokes the token"
    );
    let (status, body) = send(fixture.app(), post_token(&device_a, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("not one this console issued, or it was revoked"),
        "a revoked token is not distinguished from an unissued one on the wire: {body}"
    );

    let denials = denial_lines(&fixture);
    assert!(
        denials.iter().any(
            |line| line["detail"] == json!("unknown_api_token") && line["status"] == json!(401)
        ),
        "the unknown/revoked credential is a denial line: {denials:?}"
    );
    assert!(
        denials
            .iter()
            .all(|line| line["detail"] != json!("api_token_device_mismatch")),
        "a live token used elsewhere is authenticated, so it is not a denial line"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["detail"] == json!("api_token_device_mismatch")
            && line["device_id"] == json!(device_b)
            && line.get("token_id").is_none()),
        "the foreign-device attempt is in the operator's audit and names no token: {audit:?}"
    );

    for request in [
        get("/tokens", None),
        post_json("/tokens", json!({})),
        post_json(&format!("/tokens/{id}/rotate"), json!({})),
        delete(&format!("/tokens/{id}"), None),
    ] {
        let (status, _) = send(fixture.app(), request).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "management needs the operator"
        );
    }
}

/// **A 401 TELLS THE CLIENT WHICH DOOR AND WHY.** Missing, non-bearer and unreadable credentials all
/// name the endpoint and carry the HTTP challenge; the body keeps the stable `unauthorized` code.
#[tokio::test]
async fn a_refused_bearer_names_the_door_and_the_challenge() {
    let fixture = Fixture::new("mcp-401-shape");
    let (device_id, _token) = fixture.register(&signing_key(0xc1)).await;
    let door = format!("/mcp/{}…", &device_id[..12]);

    for (authorization, reason) in [
        (None, "carried no bearer token"),
        (Some("Basic abcd"), "is not a Bearer token"),
    ] {
        let (status, headers, body) = send_with_headers(
            fixture.app(),
            standard_request(
                &device_id,
                authorization,
                Some("application/json"),
                Some("application/json"),
                Body::from(ping_request().to_string()),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{authorization:?}: {body}"
        );
        assert_eq!(body["error"], json!("unauthorized"));
        let message = body["message"].as_str().expect("a reason");
        assert!(message.contains(&door), "{authorization:?}: {message}");
        assert!(message.contains(reason), "{authorization:?}: {message}");
        assert!(
            message.contains("Authorization: Bearer"),
            "the sentence names the header to send: {message}"
        );
        assert_eq!(
            headers
                .get(header::WWW_AUTHENTICATE)
                .and_then(|value| value.to_str().ok()),
            Some("Bearer realm=\"summrise-console\""),
            "no credential at all gets the bare challenge"
        );
    }

    // A Bearer value that is not a token or a grant is a presented-but-invalid credential, and the
    // challenge says so.
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        standard_request(
            &device_id,
            Some("Bearer zz"),
            Some("application/json"),
            Some("application/json"),
            Body::from(ping_request().to_string()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("neither a grant nor a token this console issued"),
        "{body}"
    );
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\"")
    );

    // The fleet door names itself too, and says which credential it takes.
    let (status, _, body) = send_with_headers(
        fixture.app(),
        Request::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(Body::from(ping_request().to_string()))
            .expect("the request builds"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let message = body["message"].as_str().expect("a reason");
    assert!(message.contains("/mcp/all"), "{message}");
    assert!(message.contains("fleet token"), "{message}");
}

/// **A REFUSED BEARER IS ATTRIBUTABLE, AND A VALID TOKEN IS STILL NAMED BY ID.**
///
/// The denial line carries a one-way fingerprint of the presented value, its length class, the
/// route and the peer, never the value. The fingerprint is stable for one credential and differs
/// for another, which is what lets an operator match a line to the token store. The valid token's
/// refused call stays in the operator's audit, named by its record id, exactly as before.
#[tokio::test]
async fn a_denial_is_fingerprinted_and_a_valid_token_is_still_named_by_id() {
    let fixture = Fixture::new("denial-attribution");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xc4)).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;
    let peer = Ipv4Addr::new(203, 0, 113, 7);

    let bogus = format!("srm_{}", "11".repeat(32));
    let (status, _) = send(
        fixture.app(),
        from_peer(aggregate_request(&bogus, ping_request()), peer),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denials = denial_lines(&fixture);
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["kind"], json!("denied"));
    assert_eq!(line["status"], json!(401));
    assert_eq!(line["detail"], json!("unknown_api_token"));
    assert_eq!(line["route"], json!("/mcp/all"));
    assert_eq!(line["source"], json!("203.0.113.7"));
    assert_eq!(line["credential_len"], json!("64-127"));
    let fingerprint = line["credential_fp"]
        .as_str()
        .expect("a fingerprint for a presented credential")
        .to_owned();
    assert_eq!(fingerprint.len(), 8);
    assert!(fingerprint.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(
        !line.to_string().contains(&bogus),
        "the token is never stored: {line}"
    );

    let newest_fingerprint = || -> String {
        denial_lines(&fixture)
            .last()
            .and_then(|line| line["credential_fp"].as_str().map(str::to_owned))
            .expect("the newest denial carries a fingerprint")
    };
    // The same credential fingerprints the same; a different one does not.
    let (status, _) = send(
        fixture.app(),
        from_peer(aggregate_request(&bogus, ping_request()), peer),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        newest_fingerprint(),
        fingerprint,
        "the same credential fingerprints the same"
    );
    let other = format!("srm_{}", "22".repeat(32));
    let (status, _) = send(
        fixture.app(),
        from_peer(aggregate_request(&other, ping_request()), peer),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_ne!(
        newest_fingerprint(),
        fingerprint,
        "a different credential fingerprints differently"
    );

    // The valid token's call that failed authorization is still the audit's, by record id.
    let (status, _) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {
                    "name": "files.read",
                    "arguments": { "device": "deadbeef" },
                },
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["token_id"] == json!(token_id)),
        "the valid token is still named by id: {audit:?}"
    );
}

/// A valid token at a machine that does not exist is answered exactly like one at another
/// machine: the registry is not consulted for an id the credential does not name, so the console
/// cannot be used to learn which ids exist. The 401 names only the token's own door.
#[tokio::test]
async fn a_valid_token_at_an_unknown_machine_is_not_a_registry_probe() {
    let fixture = Fixture::new("token-unknown-machine");
    let (device_id, _token) = fixture.register(&signing_key(0xc2)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "reader", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let missing = "cd".repeat(32);
    let (status, body) = send(fixture.app(), post_token(&missing, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    let message = body["message"].as_str().expect("a reason");
    assert!(
        message.contains(&format!("/mcp/{}…", &device_id[..12])),
        "the refusal names the door the token opens: {message}"
    );
    assert!(
        !message.contains(&missing),
        "the guessed id is never named beyond its bounded door echo: {message}"
    );
    assert!(
        !message.contains("no machine") && !message.contains("Machines page"),
        "the registry never answered, so it is never quoted: {message}"
    );
}

/// An unknown `device` in an aggregate call is a bad argument, not a token-scope refusal: the
/// operator is sent to check the id, not to mint another token.
#[tokio::test]
async fn an_unknown_device_in_an_aggregate_call_is_not_a_scope_refusal() {
    let fixture = Fixture::new("aggregate-unknown-machine");
    let (device_id, _token) = fixture.register(&signing_key(0xc3)).await;
    let session = fixture.authenticate().await;
    let (_token_id, fleet) =
        aggregate_token_for(&fixture, &session, &[device_id], &["state.get"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &fleet,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {
                    "name": "state.get",
                    "arguments": { "device": "deadbeefdeadbeef" }
                }
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body["error"]["code"],
        json!(-32602),
        "an unknown machine is invalid params, not the token's -32001: {body}"
    );
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains("unknown device"), "{message}");
    assert!(message.contains("deadbeefdeadbeef"), "{message}");
    assert!(message.contains("Machines page"), "{message}");
    assert_eq!(body["error"]["data"]["device"], json!("deadbeefdeadbeef"));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("deadbeefdeadbeef")
            && line["detail"] == json!("unknown_device")),
        "{audit:?}"
    );
}

/// Removing a device removes its tokens with it: no token outlives the machine it was scoped to.
#[tokio::test]
async fn removing_a_device_revokes_its_tokens() {
    let fixture = Fixture::new("token-device-removed");
    let (device_id, _channel) = fixture.register(&signing_key(0xb5)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{device_id}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list, json!([]), "the device's token is gone: {list}");
    assert!(
        audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("token_revoke")
                && line["device_id"] == json!(device_id)
                && line["detail"] == json!("device_removed")),
        "the removal is audited with the device"
    );
}

/// Every refusal is the console's typed code, not a prose error.
#[tokio::test]
async fn token_management_refusals_are_typed() {
    let fixture = Fixture::new("token-refusals");
    let (device_id, _token) = fixture.register(&signing_key(0xb5)).await;
    let session = fixture.authenticate().await;

    let long = "n".repeat(81);
    let cases = [
        ("   ", StatusCode::BAD_REQUEST, "name_empty"),
        (long.as_str(), StatusCode::BAD_REQUEST, "invalid_name"),
    ];
    for (name, expected, code) in cases {
        let (status, body) = fixture
            .create_token(&session, &device_id, name, &["files.read"], false)
            .await;
        assert_eq!(status, expected, "{code}: {body}");
        assert_eq!(body["error"], json!(code));
    }

    let (status, body) = fixture
        .create_token(&session, &device_id, "no-tools", &[], false)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("empty_tools"));

    let (status, body) = fixture
        .create_token(
            &session,
            &device_id,
            "unknown-tool",
            &["no.such.tool"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));

    let unknown_device = "cd".repeat(32);
    let (status, body) = fixture
        .create_token(&session, &unknown_device, "ghost", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], json!("unknown_device"));

    let (status, body) = send(
        fixture.app(),
        delete(&format!("/tokens/{}", "ee".repeat(32)), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], json!("no_such_token"));

    for index in 0..64 {
        let (status, body) = fixture
            .create_token(
                &session,
                &device_id,
                &format!("client-{index}"),
                &["files.read"],
                false,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "token {index}: {body}");
    }
    let (status, body) = fixture
        .create_token(&session, &device_id, "one-too-many", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"], json!("too_many_tokens"));
}

/// A token minted with a lifetime reports the absolute date in its answer, in the list and after a
/// restart: the operator can see when it will stop working.
#[tokio::test]
async fn a_token_created_with_a_lifetime_reports_when_it_expires() {
    let fixture = Fixture::new("token-expiry-create");
    let (device_id, _token) = fixture.register(&signing_key(0xba)).await;
    let session = fixture.authenticate().await;
    let now = fixture.now_ms();
    let thirty_days_s = 30 * 24 * 3_600;
    let thirty_days_ms = thirty_days_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(thirty_days_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["expires_at_ms"],
        json!(now + thirty_days_ms),
        "the create answer carries the date"
    );

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(now + thirty_days_ms),
        "the list shows the date: {list}"
    );

    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let (status, list) = send(restarted.router(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(now + thirty_days_ms),
        "a restart keeps the date: {list}"
    );
}

/// Absent is permanent and stays absent: a create without the field, its list row, and a rotation
/// all carry no expiry fact.
#[tokio::test]
async fn a_token_created_without_a_lifetime_is_permanent() {
    let fixture = Fixture::new("token-expiry-default");
    let (device_id, _token) = fixture.register(&signing_key(0xbb)).await;
    let session = fixture.authenticate().await;

    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert!(
        created.get("expires_at_ms").is_none(),
        "an absent lifetime is no fact: {created}"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list[0].get("expires_at_ms").is_none(),
        "the list omits the absent fact: {list}"
    );

    let id = created["id"].as_str().expect("an id").to_owned();
    fixture.advance_ms(1_000);
    let (status, rotated) = fixture.rotate_token(&session, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated}");
    assert!(
        rotated.get("expires_at_ms").is_none(),
        "rotation keeps a permanent token permanent: {rotated}"
    );
}

/// At `now == expires_at_ms` the token is expired: 401, a denial detail naming expiry, no grant, no
/// last use and no audit line. The check comes before the scope check, so a foreign device sees the
/// same expiry refusal rather than a device mismatch.
#[tokio::test]
async fn an_expired_token_is_refused_as_expired_without_a_grant_or_an_audit() {
    // A short `/mcp` wait, so the pre-implementation run fails fast instead of waiting for a device
    // that was never meant to answer.
    let fixture = Fixture::with_timeout("token-expired", Duration::from_millis(200));
    let server = TestServer::start(&fixture.console).await;
    let (device_a, _token_a, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbc)).await;
    let (device_b, _token_b) = fixture.register(&signing_key(0xbd)).await;
    let session = fixture.authenticate().await;
    let created_at = fixture.now_ms();
    let one_hour_s = 3_600;
    let one_hour_ms = one_hour_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_a,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(one_hour_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let expires_at_ms = created_at + one_hour_ms;
    assert_eq!(created["expires_at_ms"], json!(expires_at_ms));

    fixture.advance_ms(one_hour_ms);
    assert_eq!(fixture.now_ms(), expires_at_ms, "the clock is at the edge");
    let audit_before = audit_lines(&fixture).len();
    let denials_before = denial_lines(&fixture).len();

    let (status, body) = send(fixture.app(), post_token(&device_a, &token, ping_request())).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "an expired token is a credential failure: {body}"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("bearer token has expired"),
        "{body}"
    );

    let (status, body) = send(fixture.app(), post_token(&device_b, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body["error"],
        json!("unauthorized"),
        "the wire code does not distinguish the reasons"
    );
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("bearer token has expired"),
        "the sentence names expiry even on the foreign device: {body}"
    );

    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(frame.is_err(), "an expired token must not mint a grant");

    let denials: Vec<Value> = denial_lines(&fixture)
        .into_iter()
        .skip(denials_before)
        .collect();
    assert_eq!(
        denials.len(),
        2,
        "each attempt is a denial line: {denials:?}"
    );
    assert!(
        denials.iter().all(
            |line| line["detail"] == json!("expired_api_token") && line["status"] == json!(401)
        ),
        "the detail names expiry, even on the foreign device: {denials:?}"
    );
    assert_eq!(
        audit_lines(&fixture).len(),
        audit_before,
        "neither attempt touches the operator's audit"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list[0].get("last_used_ms").is_none(),
        "an expired token is not marked used: {list}"
    );
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(expires_at_ms),
        "the list still shows the date: {list}"
    );
}

/// One millisecond before expiry the token still mints a grant: the boundary belongs to the refusal.
#[tokio::test]
async fn a_token_works_one_millisecond_before_it_expires() {
    let fixture = Fixture::new("token-almost-expired");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbe)).await;
    let session = fixture.authenticate().await;
    let created_at = fixture.now_ms();
    let one_hour_s = 3_600;
    let one_hour_ms = one_hour_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(one_hour_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    fixture.advance_ms(one_hour_ms - 1);
    assert_eq!(fixture.now_ms(), created_at + one_hour_ms - 1);
    let request = json!({ "jsonrpc": "2.0", "id": 41, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let token = &frame["token"];
        assert!(
            token["token_id"].as_str().is_some(),
            "the frame carries a token scope"
        );
        assert_eq!(
            token["expires_at_ms"],
            json!(created_at + one_hour_ms),
            "the scope carries the token's own expiry"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 41, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(
        status,
        StatusCode::OK,
        "one millisecond before expiry is valid: {body}"
    );
    assert_eq!(body["result"]["tools"], json!([]));
}

/// Rotation starts a fresh version of the old policy: a thirty-day token rotates to now plus thirty
/// days, not the old absolute date, and a permanent one stays permanent.
#[tokio::test]
async fn rotation_carries_the_tokens_lifetime() {
    let fixture = Fixture::new("token-rotate-expiry");
    let (device_id, _token) = fixture.register(&signing_key(0xbf)).await;
    let session = fixture.authenticate().await;
    let created_at = fixture.now_ms();
    let thirty_days_s = 30 * 24 * 3_600;
    let thirty_days_ms = thirty_days_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(thirty_days_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("an id").to_owned();
    assert_eq!(created["expires_at_ms"], json!(created_at + thirty_days_ms));

    fixture.advance_ms(5_000);
    let rotated_at = fixture.now_ms();
    let (status, rotated) = fixture.rotate_token(&session, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated}");
    assert_eq!(rotated["created_at_ms"], json!(rotated_at));
    assert_eq!(
        rotated["expires_at_ms"],
        json!(rotated_at + thirty_days_ms),
        "the policy is thirty days from the rotation, not the old date"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(rotated_at + thirty_days_ms),
        "the list shows the new date: {list}"
    );

    let (status, permanent) = fixture
        .create_token(&session, &device_id, "permanent", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{permanent}");
    let permanent_id = permanent["id"].as_str().expect("an id").to_owned();
    let (status, rotated_permanent) = fixture.rotate_token(&session, &permanent_id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated_permanent}");
    assert!(
        rotated_permanent.get("expires_at_ms").is_none(),
        "a permanent token stays permanent: {rotated_permanent}"
    );
}

/// A lifetime outside one hour to one year is the console's typed 400, and mints nothing.
#[tokio::test]
async fn a_token_expiry_outside_the_window_is_a_typed_400() {
    let fixture = Fixture::new("token-expiry-bounds");
    let (device_id, _token) = fixture.register(&signing_key(0xc0)).await;
    let session = fixture.authenticate().await;

    for (expires_in_s, code) in [(3_599, "expiry_too_short"), (31_536_001, "expiry_too_long")] {
        let (status, body) = fixture
            .create_token_with_expiry(
                &session,
                &device_id,
                "bounds",
                &["files.read"],
                false,
                Some(expires_in_s),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{code}: {body}");
        assert_eq!(body["error"], json!(code));
    }

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list, json!([]), "a refused expiry mints nothing: {list}");
}

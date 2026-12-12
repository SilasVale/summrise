//! session transactions carried by terminal calls.

use crate::common::{
    answer_already_open, answer_begin, answer_error, answer_refused, answer_tool, audit_lines,
    bearer, connected_device, expect_begin, expect_call, frame_arguments, frame_tool, frame_txn,
    get, journal_read_answer, next_json_raw, open_channel, open_events, post_json_bearer,
    post_token, present_device, raw_get, read_until, read_until_after, send, signing_key, Fixture,
    TestServer,
};
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

// ---- the console's context transaction and every forwarded call (round 22, task 5) ---------------

/// One page call over the operator's own `/mcp` door: no grant, so it is the console's own action.
async fn page_call(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    request: Value,
) -> (StatusCode, Value) {
    send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            session,
            json!({ "device_id": device_id, "request": request }),
        ),
    )
    .await
}

fn tools_call(id: u64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
}

/// **ONE SESSION, ONE TRANSACTION.** A person typing in a terminal: the console opens one
/// session-bound `by: console` transaction for that session, tags every write and the close with it,
/// and commits it when the close succeeds. The device sees exactly one begin.
#[tokio::test]
async fn terminal_close_on_an_old_device_commits_the_session_transaction() {
    let fixture = Fixture::new("txn-one-console-session");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa4)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let (begin, purpose) = expect_begin(&mut device).await;
        assert_eq!(
            begin["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "a session-bound transaction names its session: {begin}"
        );
        assert!(
            purpose.contains("session-1"),
            "the purpose says which session this is: {purpose}"
        );
        answer_begin(&mut device, &begin, "txn-1").await;

        let first = expect_call(&mut device, "terminal.write").await;
        assert_eq!(frame_txn(&first), Some("txn-1"), "{first}");
        answer_tool(
            &mut device,
            &first,
            json!({ "id": "session-1", "written": 8 }),
        )
        .await;

        let second = expect_call(&mut device, "terminal.write").await;
        assert_eq!(
            frame_txn(&second),
            Some("txn-1"),
            "a second write rides the same transaction, never a second begin: {second}"
        );
        answer_tool(
            &mut device,
            &second,
            json!({ "id": "session-1", "written": 8 }),
        )
        .await;

        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(frame_txn(&close), Some("txn-1"), "{close}");
        answer_tool(&mut device, &close, json!({ "id": "session-1" })).await;

        let commit = expect_call(&mut device, "txn.commit").await;
        assert_eq!(
            frame_arguments(&commit)["txn"],
            json!("txn-1"),
            "closing the session commits the transaction it ran under: {commit}"
        );
        answer_tool(
            &mut device,
            &commit,
            json!({ "txn": "txn-1", "state": "committed" }),
        )
        .await;
    };

    let page = async {
        for (id, data) in [(1u64, "echo one\n"), (2, "echo two\n")] {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "terminal.write",
                    json!({ "id": "session-1", "data": data }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "write {id}: {body}");
        }
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(3, "terminal.close", json!({ "id": "session-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "close: {body}");
    };

    tokio::join!(page, device_side);
}

/// A new device has already aborted the session transaction when it answers `terminal.close`.
/// The console forgets that cached id without committing an ended record, and the next call for the
/// same session begins a fresh transaction.
#[tokio::test]
async fn terminal_close_on_a_new_device_forgets_the_aborted_session_transaction() {
    let fixture = Fixture::new("txn-terminal-close-new-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;

    let page = async {
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(1, "terminal.close", json!({ "id": "session-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "close: {body}");
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                2,
                "terminal.write",
                json!({ "id": "session-1", "data": "again" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "next write: {body}");
    };

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(frame_txn(&close), Some("txn-1"), "{close}");
        answer_tool(
            &mut device,
            &close,
            json!({ "closed": true, "txn_aborted": "txn-1" }),
        )
        .await;
        let next = expect_begin(&mut device).await;
        assert_eq!(
            next.0["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "the next call opens a fresh transaction for the same session: {next:?}"
        );
        answer_begin(&mut device, &next.0, "txn-2").await;
        let write = expect_call(&mut device, "terminal.write").await;
        assert_eq!(frame_txn(&write), Some("txn-2"), "{write}");
        answer_tool(
            &mut device,
            &write,
            json!({ "id": "session-1", "written": 5 }),
        )
        .await;
    };

    tokio::join!(page, device_side);
}

/// `txn_aborted: null` still carries the new-device cleanup fact. The console forgets the cached
/// session transaction without committing it, and the next call opens a fresh transaction.
#[tokio::test]
async fn terminal_close_with_null_txn_aborted_still_forgets_the_cached_transaction() {
    let fixture = Fixture::new("txn-terminal-close-null-abort");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;

    let page = async {
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(1, "terminal.close", json!({ "id": "session-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "close: {body}");
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                2,
                "terminal.write",
                json!({ "id": "session-1", "data": "again" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "next write: {body}");
    };

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(frame_txn(&close), Some("txn-1"), "{close}");
        answer_tool(
            &mut device,
            &close,
            json!({ "closed": true, "txn_aborted": null }),
        )
        .await;
        let next = expect_begin(&mut device).await;
        assert_eq!(
            next.0["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "the null cleanup fact still clears the old cache: {next:?}"
        );
        answer_begin(&mut device, &next.0, "txn-2").await;
        let write = expect_call(&mut device, "terminal.write").await;
        assert_eq!(frame_txn(&write), Some("txn-2"), "{write}");
        answer_tool(
            &mut device,
            &write,
            json!({ "id": "session-1", "written": 5 }),
        )
        .await;
    };

    tokio::join!(page, device_side);
}

/// A second call on the same session never opens a second transaction: the working record is the
/// session's, and replacing it would invent a boundary the person never made.
#[tokio::test]
async fn a_second_begin_is_never_sent_for_one_session() {
    let fixture = Fixture::new("txn-no-second-begin");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa5)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        for index in 0..3 {
            let call = expect_call(&mut device, "terminal.write").await;
            assert_eq!(frame_txn(&call), Some("txn-1"), "write {index}: {call}");
            answer_tool(
                &mut device,
                &call,
                json!({ "id": "session-1", "written": 1 }),
            )
            .await;
        }
    };

    let page = async {
        for id in 0..3u64 {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "terminal.write",
                    json!({ "id": "session-1", "data": "x" }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "write {id}: {body}");
        }
    };

    tokio::join!(page, device_side);
}

/// The terminal's stream is a `terminal.read` like any other: it carries the session's transaction,
/// so the device admits the parked read the page opened before anyone typed.
#[tokio::test]
async fn the_terminal_stream_and_poll_carry_the_session_transaction() {
    let fixture = Fixture::new("txn-stream-poll");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa6)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "txn-stream");

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        assert_eq!(
            begin["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "the stream's transaction is the session's: {begin}"
        );
        answer_begin(&mut device, &begin, "txn-1").await;
        let read = expect_call(&mut device, "terminal.read").await;
        assert_eq!(
            frame_txn(&read),
            Some("txn-1"),
            "the parked read carries the session transaction: {read}"
        );
        answer_tool(
            &mut device,
            &read,
            json!({ "data": "txn-stream", "cursor": 10, "alive": true }),
        )
        .await;
        // Leave the next read parked: a quiet session is not an error.
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
    };

    let (body, ()) = tokio::join!(stream, device_side);
    assert!(body.contains("txn-stream"), "{body}");
}

/// New devices exempt journal diagnostics, so consecutive page reads neither open nor reuse a
/// console-owned device transaction.
#[tokio::test]
async fn the_journal_reads_are_untagged_and_cache_no_device_transaction() {
    let fixture = Fixture::new("txn-journal-untagged");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let join = expect_call(&mut device, "journal.get").await;
        assert_eq!(frame_txn(&join), None, "the join is untagged: {join}");
        answer_tool(
            &mut device,
            &join,
            json!({
                "traces": ["a"],
                "missing": [],
                "journal": true,
                "bounded": false,
                "oldest_seq": 1,
                "last_seq": 2,
            }),
        )
        .await;

        let read = expect_call(&mut device, "journal.read").await;
        assert_eq!(
            frame_txn(&read),
            None,
            "the next read neither carries nor opens a cached transaction: {read}"
        );
        answer_tool(
            &mut device,
            &read,
            json!({
                "journal": true,
                "oldest_seq": 1,
                "last_seq": 2,
                "rows": [],
                "more": false,
            }),
        )
        .await;
        assert!(
            tokio::time::timeout(Duration::from_millis(100), next_json_raw(&mut device))
                .await
                .is_err(),
            "the reads leave no transaction begin or commit behind"
        );
    };

    let page = async {
        let (status, body) = send(
            fixture.app(),
            get(
                &format!("/audit/join?device={device_id}&traces=a"),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "join: {body}");
        assert_eq!(body["joined"], json!(["a"]), "{body}");

        let (status, body) = send(
            fixture.app(),
            get(&format!("/journal/read?device={device_id}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "window: {body}");
        assert_eq!(body["journal"], json!(true), "{body}");
    };

    tokio::join!(page, device_side);
}

/// An older device still requires a transaction for journal reads. Only that explicit refusal opens
/// the console's existing tagged fallback; the first probe remains untagged.
#[tokio::test]
async fn an_old_device_journal_read_falls_back_to_a_tagged_retry() {
    let fixture = Fixture::new("txn-journal-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let untagged = expect_call(&mut device, "journal.read").await;
        assert_eq!(frame_txn(&untagged), None, "probe first: {untagged}");
        answer_refused(
            &mut device,
            &untagged,
            "journal.read: txn_required: this call needs a working transaction",
        )
        .await;

        let (begin, _purpose) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-old-device").await;
        let tagged = expect_call(&mut device, "journal.read").await;
        assert_eq!(
            frame_txn(&tagged),
            Some("txn-old-device"),
            "only txn_required activates the old-device fallback: {tagged}"
        );
        answer_tool(
            &mut device,
            &tagged,
            journal_read_answer(1, 2, json!([]), false),
        )
        .await;
    };

    let page = send(
        fixture.app(),
        get(&format!("/journal/read?device={device_id}"), Some(&session)),
    );
    let ((status, body), ()) = tokio::join!(page, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journal"], json!(true), "{body}");
}

/// A page call that names no session — Files, Browser, Monitor, Plugins, Forward — rides the one
/// device-scope transaction the console opened for that machine. One begin, five calls.
#[tokio::test]
async fn a_session_less_page_call_rides_the_device_scope_transaction() {
    let fixture = Fixture::new("txn-device-scope");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;
    let short = &device_id[..12];

    let tools = [
        (
            "files.write",
            json!({ "path": "notes.txt", "content": "hi" }),
        ),
        ("browser.open", json!({ "url": "https://example.test" })),
        (
            "monitor.add",
            json!({ "host": "example.test", "port": 443, "kind": "tcp", "interval_ms": 5000 }),
        ),
        ("plugins.logs", json!({ "namespace": "hello" })),
        (
            "forward.add",
            json!({
                "name": "a-rule",
                "listen": "127.0.0.1:9000",
                "target": "127.0.0.1:9001",
                "via": "user@example.test:22",
                "auth": { "kind": "key", "path": "/tmp/key" },
            }),
        ),
    ];

    let device_side = async {
        let (begin, purpose) = expect_begin(&mut device).await;
        assert_eq!(
            purpose,
            format!("your console on {short}…"),
            "the console names the machine it is acting on"
        );
        answer_begin(&mut device, &begin, "txn-1").await;
        for (index, (tool, _)) in tools.iter().enumerate() {
            let call = expect_call(&mut device, tool).await;
            assert_eq!(
                frame_txn(&call),
                Some("txn-1"),
                "{tool} ({index}) rides the device-scope transaction: {call}"
            );
            answer_tool(&mut device, &call, json!({ "ok": true })).await;
        }
    };

    let page = async {
        for (index, (tool, arguments)) in tools.iter().enumerate() {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(index as u64, tool, arguments.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{tool}: {body}");
        }
    };

    tokio::join!(page, device_side);
}

/// **NO PTY IS CREATED TO SATISFY THE GATE.** A Files-only visit never calls `terminal.create`; the
/// session list the page reads is the machine's own, unchanged by the console's bookkeeping.
#[tokio::test]
async fn no_pty_is_created_for_the_gate() {
    let fixture = Fixture::new("txn-no-pty");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa9)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        // The page's session list: an exempt read, so it is never tagged and opens nothing.
        let list = expect_call(&mut device, "terminal.list").await;
        assert_eq!(
            frame_arguments(&list).get("txn"),
            None,
            "the read-only catalogue is exempt: {list}"
        );
        answer_tool(&mut device, &list, json!({ "sessions": [] })).await;

        // The Files write opens the device transaction on demand — not a PTY.
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let write = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&write), Some("txn-1"), "{write}");
        answer_tool(
            &mut device,
            &write,
            json!({ "path": "notes.txt", "bytes": 2 }),
        )
        .await;

        // Nothing a gate needed may look like a session: no create, no read.
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
    };

    let page = async {
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(1, "terminal.list", json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let listed: Value = serde_json::from_str(
            body["result"]["content"][0]["text"]
                .as_str()
                .expect("the device's list text"),
        )
        .expect("the list is JSON");
        assert_eq!(
            listed["sessions"],
            json!([]),
            "the machine's own list: {body}"
        );

        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                2,
                "files.write",
                json!({ "path": "notes.txt", "content": "hi" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    };

    tokio::join!(page, device_side);
}

/// A client token's call is the device's gate to meet, never the console's: the console forwards it
/// untouched, with no begin of its own. The console holds no authority to open work for a token.
#[tokio::test]
async fn the_console_never_auto_opens_for_a_client_token() {
    let fixture = Fixture::new("txn-client-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb0)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "a client", &["files.write"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the secret").to_owned();

    let request = tools_call(
        31,
        "files.write",
        json!({ "path": "token.txt", "content": "hi" }),
    );
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(
            frame_tool(&frame),
            Some("files.write"),
            "a token's call is never preceded by the console's begin: {frame}"
        );
        assert_eq!(
            frame_arguments(&frame).get("txn"),
            None,
            "the console adds no transaction to a client's call: {frame}"
        );
        answer_tool(&mut device, &frame, json!({ "path": "token.txt" })).await;
    };

    let call = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let ((status, body), ()) = tokio::join!(call, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["isError"],
        json!(false),
        "the device's answer crosses unchanged: {body}"
    );
}

/// The exempt and bootstrap tools are read from the registry table, never tagged: `terminal.create`
/// is what makes a transaction possible, and the catalogue, the goal and the transaction tools need
/// none. No begin is sent for any of them.
#[tokio::test]
async fn an_exempt_or_bootstrap_tool_is_not_tagged() {
    let fixture = Fixture::new("txn-exempt");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb1)).await;
    let session = fixture.authenticate().await;

    let script = [
        (
            "terminal.create",
            json!({ "kind": "pty" }),
            json!({ "id": "session-1", "kind": "pty" }),
        ),
        ("terminal.list", json!({}), json!({ "sessions": [] })),
        (
            "txn.begin",
            json!({ "purpose": "the page's own claim" }),
            json!({ "txn": "txn-9", "started_at_ms": 1 }),
        ),
        (
            "terminal.goal",
            json!({ "id": "session-1", "action": "clear" }),
            json!({ "id": "session-1", "goal": null }),
        ),
    ];

    let device_side = async {
        for (index, (tool, _, answer_body)) in script.iter().enumerate() {
            let frame = next_json_raw(&mut device).await;
            if frame_tool(&frame) == Some("txn.begin") && *tool != "txn.begin" {
                panic!("{tool} must not be preceded by a begin: {frame}");
            }
            assert_eq!(frame_tool(&frame), Some(*tool), "{tool}: {frame}");
            assert_eq!(
                frame_arguments(&frame).get("txn"),
                None,
                "{tool} ({index}) is not tagged: {frame}"
            );
            answer_tool(&mut device, &frame, answer_body.clone()).await;
        }
    };

    let page = async {
        for (index, (tool, arguments, _)) in script.iter().enumerate() {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(index as u64, tool, arguments.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{tool}: {body}");
        }
    };

    tokio::join!(page, device_side);
}

/// A device older than the transaction tools gets no tag and is never called a liar for it: the
/// console asks once, reads the device's own "no such tool", and forwards the call untouched. The
/// page's record says nothing rather than inventing a transaction — "not recorded", not a fiction.
#[tokio::test]
async fn a_device_without_txn_tools_gets_no_tag_and_says_not_recorded() {
    let fixture = Fixture::new("txn-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        // The one probe: an old build does not offer `txn.begin`, and says so as an unknown tool.
        let probe = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&probe), Some("txn.begin"), "{probe}");
        answer_error(
            &mut device,
            &probe,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32602, "message": "unknown tool: txn.begin" },
            }),
        )
        .await;

        let first = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_arguments(&first).get("txn"),
            None,
            "an old device is forwarded untagged: {first}"
        );
        answer_tool(&mut device, &first, json!({ "path": "notes.txt" })).await;

        // The device said it once; the console does not ask again.
        let second = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_arguments(&second).get("txn"),
            None,
            "no second probe, no invented tag: {second}"
        );
        answer_tool(&mut device, &second, json!({ "path": "notes.txt" })).await;
    };

    let page = async {
        for id in [1u64, 2] {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "files.write",
                    json!({ "path": "notes.txt", "content": "hi" }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    };

    tokio::join!(page, device_side);

    // The console's own record does not claim a transaction it never had.
    let lines = audit_lines(&fixture);
    let calls: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == json!("files.write"))
        .collect();
    assert_eq!(calls.len(), 2, "{lines:?}");
    for line in calls {
        assert!(
            line.get("txn").is_none(),
            "a device that records no transaction leaves the console's row unrecorded: {line}"
        );
    }
}

/// A cached transaction the device no longer holds is re-begun **once** and the call retried once;
/// if the retry is refused too, the device's own sentence is what the caller reads.
#[tokio::test]
async fn a_refused_cached_txn_re_begins_once() {
    let fixture = Fixture::new("txn-rebegin-once");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb3)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        // First call: the console opens txn-1 and the call succeeds.
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let first = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&first), Some("txn-1"), "{first}");
        answer_tool(&mut device, &first, json!({ "path": "one.txt" })).await;

        // Second call: the device restarted and no longer holds txn-1.
        let stale = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&stale), Some("txn-1"), "{stale}");
        answer_refused(
            &mut device,
            &stale,
            "files.write: txn_unknown: no transaction with that id is open on this device",
        )
        .await;

        // Exactly one re-begin, then the same call retried under the new id.
        let (rebegun, _) = expect_begin(&mut device).await;
        assert_eq!(
            rebegun["mcp"]["params"]["arguments"].get("session"),
            None,
            "the replacement is the same scope: {rebegun}"
        );
        answer_begin(&mut device, &rebegun, "txn-2").await;
        let retried = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_txn(&retried),
            Some("txn-2"),
            "the retry rides the transaction the device just minted: {retried}"
        );
        answer_tool(&mut device, &retried, json!({ "path": "two.txt" })).await;

        // Third call: the device is gone again, and refuses the retry too. The console stops after
        // one re-begin and hands the device's sentence to the caller.
        let stale_again = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&stale_again), Some("txn-2"), "{stale_again}");
        answer_refused(
            &mut device,
            &stale_again,
            "files.write: txn_unknown: no transaction with that id is open on this device",
        )
        .await;
        let (last_begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &last_begin, "txn-3").await;
        let last = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&last), Some("txn-3"), "{last}");
        answer_refused(
            &mut device,
            &last,
            "files.write: txn_unknown: no transaction with that id is open on this device",
        )
        .await;

        // No fourth begin: the refusal is surfaced, not retried forever.
        let extra = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
        assert!(
            extra.is_err(),
            "the console re-begins once and then stops: {extra:?}"
        );
    };

    let page = async {
        for id in [1u64, 2] {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "files.write",
                    json!({ "path": "one.txt", "content": "hi" }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "call {id}: {body}");
        }

        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                3,
                "files.write",
                json!({ "path": "two.txt", "content": "hi" }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the device's refusal is the answer: {body}"
        );
        assert_eq!(body["result"]["isError"], json!(true), "{body}");
        let text = body["result"]["content"][0]["text"]
            .as_str()
            .expect("the device's sentence");
        assert!(
            text.contains("txn_unknown"),
            "the sentence is the device's: {text}"
        );
    };

    tokio::join!(page, device_side);
}

/// A transaction's own row carries what only its answer knows: the begin's minted id, and the end's
/// receipt. Without them a begin is an orphan row and the calls under it have no purpose.
#[tokio::test]
async fn a_proxied_transaction_begin_carries_its_id_and_a_commit_its_receipt() {
    let fixture = Fixture::new("txn-row-fields");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb4)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let begin = tokio::spawn({
        let app = fixture.app();
        let session = session.clone();
        let device_id = device_id.clone();
        async move {
            send(
                app,
                post_json_bearer(
                    "/mcp",
                    &session,
                    json!({
                        "device_id": device_id,
                        "request": tools_call(1, "txn.begin", json!({ "purpose": "verify the suite" })),
                    }),
                ),
            )
            .await
        }
    });
    let frame = expect_call(&mut device, "txn.begin").await;
    assert_eq!(
        frame_arguments(&frame).get("txn"),
        None,
        "the begin is the record's own tool, never tagged: {frame}"
    );
    answer_tool(
        &mut device,
        &frame,
        json!({ "txn": "txn-7", "started_at_ms": 1, "goal_at_start": Value::Null }),
    )
    .await;
    let (status, body) = begin.await.expect("the begin finished");
    assert_eq!(status, StatusCode::OK, "{body}");

    // The begin's row carries the id its answer minted — not an unknown, purpose-less row.
    let from = seen.len();
    read_until_after(&mut socket, &mut seen, "txn.begin", from).await;
    assert!(
        seen.contains("\"txn\":\"txn-7\""),
        "the begin row carries its own id: {seen}"
    );
    assert!(
        seen.contains("\"purpose\":\"verify the suite\""),
        "the begin row carries its purpose: {seen}"
    );

    let commit = tokio::spawn({
        let app = fixture.app();
        let session = session.clone();
        let device_id = device_id.clone();
        async move {
            send(
                app,
                post_json_bearer(
                    "/mcp",
                    &session,
                    json!({
                        "device_id": device_id,
                        "request": tools_call(2, "txn.commit", json!({ "txn": "txn-7" })),
                    }),
                ),
            )
            .await
        }
    });
    let frame = expect_call(&mut device, "txn.commit").await;
    answer_tool(
        &mut device,
        &frame,
        json!({
            "txn": "txn-7",
            "state": "committed",
            "purpose": "verify the suite",
            "observed": { "calls": 1, "failures": 0, "refusals": 0, "duration_ms": 5 },
        }),
    )
    .await;
    let (status, body) = commit.await.expect("the commit finished");
    assert_eq!(status, StatusCode::OK, "{body}");

    let from = seen.len();
    read_until_after(&mut socket, &mut seen, "receipt", from).await;
    assert!(
        seen.contains("\"state\":\"committed\""),
        "the end row carries the device's receipt: {seen}"
    );

    let lines = audit_lines(&fixture);
    let begin_line = lines
        .iter()
        .find(|line| line["tool"] == json!("txn.begin"))
        .expect("the begin's audit line");
    assert_eq!(
        begin_line["txn"],
        json!("txn-7"),
        "the console's row joins the transaction its answer minted: {begin_line}"
    );
    let commit_line = lines
        .iter()
        .find(|line| line["tool"] == json!("txn.commit"))
        .expect("the commit's audit line");
    assert_eq!(
        commit_line["txn"],
        json!("txn-7"),
        "the end row names the record it ends: {commit_line}"
    );
}

/// **A RESTARTED CONSOLE RECOVERS THE SLOT IT LEFT OPEN.** The device keeps the working device-scope
/// record of `console·operator` and names it in the refusal; when the purpose is the console's own,
/// the console adopts it and the calls continue the record instead of being locked out.
#[tokio::test]
async fn a_console_restart_adopts_the_open_context_transaction() {
    let fixture = Fixture::new("txn-restart-adopts");
    let (device_id, device_token) = fixture.register(&signing_key(0xb5)).await;
    let session = fixture.authenticate().await;

    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the first console's channel");
    let purpose = format!("your console on {}…", &device_id[..12]);

    let first = page_call(
        &fixture,
        &session,
        &device_id,
        tools_call(
            1,
            "files.write",
            json!({ "path": "one.txt", "content": "hi" }),
        ),
    );
    let device_side = async {
        let (begin, seen) = expect_begin(&mut device).await;
        assert_eq!(seen, purpose, "the first console names its own context");
        answer_begin(&mut device, &begin, "txn-1").await;
        let call = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&call), Some("txn-1"), "{call}");
        answer_tool(&mut device, &call, json!({ "path": "one.txt" })).await;
    };
    let ((status, body), ()) = tokio::join!(first, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    // The console process is gone; the device kept `txn-1` working for the same holder.
    drop(server);
    drop(device);
    let restarted = fixture.restart();
    let server = TestServer::start(&restarted).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the restarted console's channel");

    let call = send(
        restarted.router(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": tools_call(2, "files.write", json!({ "path": "two.txt", "content": "hi" })),
            }),
        ),
    );
    let device_side = async {
        let (begin, seen) = expect_begin(&mut device).await;
        assert_eq!(
            seen, purpose,
            "the restarted console asks for the same context"
        );
        answer_already_open(&mut device, &begin, "txn-1", &purpose).await;

        let call = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_txn(&call),
            Some("txn-1"),
            "the restarted console adopts the record the device named: {call}"
        );
        answer_tool(&mut device, &call, json!({ "path": "two.txt" })).await;

        let extra = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
        assert!(
            extra.is_err(),
            "an adopted record is not aborted or begun again: {extra:?}"
        );
    };
    let ((status, body), ()) = tokio::join!(call, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A record left open with another purpose is ended once and replaced once: the console never
/// aborts in a loop and never claims a context it does not recognise.
#[tokio::test]
async fn a_console_restart_aborts_a_foreign_open_context_and_begins_once() {
    let fixture = Fixture::new("txn-restart-aborts");
    let (device_id, device_token) = fixture.register(&signing_key(0xb6)).await;
    let session = fixture.authenticate().await;

    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the first console's channel");
    let purpose = format!("your console on {}…", &device_id[..12]);

    let first = page_call(
        &fixture,
        &session,
        &device_id,
        tools_call(
            1,
            "files.write",
            json!({ "path": "one.txt", "content": "hi" }),
        ),
    );
    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let call = expect_call(&mut device, "files.write").await;
        answer_tool(&mut device, &call, json!({ "path": "one.txt" })).await;
    };
    let ((status, body), ()) = tokio::join!(first, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    drop(server);
    drop(device);
    let restarted = fixture.restart();
    let server = TestServer::start(&restarted).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the restarted console's channel");

    let call = send(
        restarted.router(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": tools_call(2, "files.write", json!({ "path": "two.txt", "content": "hi" })),
            }),
        ),
    );
    let device_side = async {
        let (begin, seen) = expect_begin(&mut device).await;
        assert_eq!(seen, purpose);
        answer_already_open(
            &mut device,
            &begin,
            "txn-9",
            "a record from another context",
        )
        .await;

        let abort = expect_call(&mut device, "txn.abort").await;
        assert_eq!(
            frame_arguments(&abort)["txn"],
            json!("txn-9"),
            "the foreign record is ended by id: {abort}"
        );
        answer_tool(
            &mut device,
            &abort,
            json!({ "txn": "txn-9", "state": "aborted" }),
        )
        .await;

        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-10").await;
        let call = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_txn(&call),
            Some("txn-10"),
            "the calls ride the record just begun: {call}"
        );
        answer_tool(&mut device, &call, json!({ "path": "two.txt" })).await;

        let extra = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
        assert!(
            extra.is_err(),
            "one abort and one more begin, then the device's answer: {extra:?}"
        );
    };
    let ((status, body), ()) = tokio::join!(call, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// **ONE MACHINE'S SLOWNESS IS NOT ANOTHER MACHINE'S STALL.** The transaction book is per device:
/// the slow device holds its own begin unanswered, and the other device's forward still completes.
/// The test asserts order, not timing — the quick page returns and only then is the slow begin
/// answered; a global book would never reach that point.
#[tokio::test]
async fn a_slow_device_does_not_block_another_devices_forwarding() {
    let fixture = Fixture::new("txn-per-device-lock");
    let server = TestServer::start(&fixture.console).await;
    let (slow_id, slow_token) = fixture.register(&signing_key(0xb7)).await;
    let (quick_id, quick_token) = fixture.register(&signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let mut slow = open_channel(&server, &slow_id, &slow_token)
        .await
        .expect("the slow device's channel");
    let mut quick = open_channel(&server, &quick_id, &quick_token)
        .await
        .expect("the quick device's channel");

    let (quick_page_done, wait_for_quick_page) = tokio::sync::oneshot::channel::<()>();

    let slow_side = async move {
        // The begin is read but deliberately left unanswered: this device is the one that is slow.
        let (begin, _) = expect_begin(&mut slow).await;
        wait_for_quick_page
            .await
            .expect("the other machine's page returns first");
        answer_begin(&mut slow, &begin, "txn-slow").await;
        let call = expect_call(&mut slow, "files.write").await;
        assert_eq!(frame_txn(&call), Some("txn-slow"), "{call}");
        answer_tool(&mut slow, &call, json!({ "path": "slow.txt" })).await;
    };

    let quick_side = async move {
        let (begin, _) = expect_begin(&mut quick).await;
        answer_begin(&mut quick, &begin, "txn-quick").await;
        let call = expect_call(&mut quick, "files.write").await;
        assert_eq!(frame_txn(&call), Some("txn-quick"), "{call}");
        answer_tool(&mut quick, &call, json!({ "path": "quick.txt" })).await;
    };

    let slow_page = page_call(
        &fixture,
        &session,
        &slow_id,
        tools_call(
            1,
            "files.write",
            json!({ "path": "slow.txt", "content": "hi" }),
        ),
    );
    let quick_page = async {
        let answer = page_call(
            &fixture,
            &session,
            &quick_id,
            tools_call(
                2,
                "files.write",
                json!({ "path": "quick.txt", "content": "hi" }),
            ),
        )
        .await;
        // Only after the quick machine's whole forward returned may the slow begin be answered;
        // a book that serialised the two would deadlock before this send.
        let _ = quick_page_done.send(());
        answer
    };

    let (slow_answer, quick_answer, (), ()) =
        tokio::join!(slow_page, quick_page, slow_side, quick_side);
    assert_eq!(quick_answer.0, StatusCode::OK, "{}", quick_answer.1);
    assert_eq!(slow_answer.0, StatusCode::OK, "{}", slow_answer.1);
}

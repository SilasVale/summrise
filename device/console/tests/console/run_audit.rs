//! how runs and calls are audited.

use crate::common::{
    answer, audit_lines, audit_text, connected_device, denial_lines, get, http_status, next_json,
    open_channel, open_events, post_json, post_json_bearer, public_hex, read_until,
    seed_audit_file, send, signing_key, tools_call_answer, Fixture, TestServer, START_MS,
};
use axum::http::StatusCode;
use futures_util::SinkExt;
use serde_json::json;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[tokio::test]
async fn an_operator_mcp_call_is_one_audit_line_without_its_payload() {
    let fixture = Fixture::new("audit-mcp");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa2)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "files.read",
            "arguments": { "path": "request-body-marker-7c1f" },
        },
    });
    let response = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "result": { "content": "response-body-marker-9d2e" },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, response.clone()).await;
    };
    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body, response);

    let lines = audit_lines(&fixture);
    let kinds: Vec<Value> = lines.iter().map(|line| line["kind"].clone()).collect();
    assert_eq!(
        kinds,
        vec![
            json!("auth"),
            json!("enroll"),
            json!("register"),
            // The channel's own join: a console fact, not a call, and not what this test counts.
            json!("device"),
            json!("auth"),
            json!("grant"),
            json!("mcp")
        ],
        "one line per operator action, plus the channel boundary"
    );
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["status"], json!(200));
    assert_eq!(mcp["device_id"], json!(device_id));
    assert_eq!(mcp["ts_ms"], json!(START_MS));
    assert_eq!(
        mcp["tool"],
        json!("files.read"),
        "the audit names the tool a forwarded call used"
    );
    assert!(
        mcp.get("detail").is_none(),
        "a result needs no detail: {mcp}"
    );
    assert!(
        mcp.get("token_id").is_none(),
        "the operator route names no token: {mcp}"
    );

    let text = audit_text(&fixture);
    for marker in ["request-body-marker-7c1f", "response-body-marker-9d2e"] {
        assert!(
            !text.contains(marker),
            "the audit must never carry a payload body, found {marker}: {text}"
        );
    }
}

/// **A TOOL-CALL ERROR ENVELOPE IS ALSO A REFUSAL.** A device that predates MCP's `isError` answers
/// a refused `tools/call` with a JSON-RPC error envelope. The caller still reads it unchanged (HTTP
/// 200), but the audit must not draw it green: the envelope's message is the bounded reason, and its
/// `data` is still not the audit's.
#[tokio::test]
async fn a_tool_call_error_envelope_is_a_refusal_in_the_audit() {
    let fixture = Fixture::new("audit-mcp-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa3)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "files.read",
            "arguments": { "path": "error-request-marker-4f8a" },
        },
    });
    let error = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {
            "code": -32601,
            "message": "files.read: no such file",
            "data": { "detail": "error-data-marker-2e5d" },
        },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        let reply = json!({ "id": frame["id"].clone(), "error": error.clone() });
        device
            .send(WsMessage::Text(reply.to_string()))
            .await
            .expect("the device answers with an error envelope");
    };
    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(status, StatusCode::OK, "a JSON-RPC error is an answer");
    assert_eq!(body, error);

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["kind"], json!("mcp"));
    assert_eq!(
        mcp["status"],
        json!(424),
        "a refused tool call is refused: {mcp}"
    );
    assert_eq!(mcp["tool"], json!("files.read"));
    assert_eq!(
        mcp["detail"],
        json!("files.read: no such file"),
        "the envelope's message is the bounded reason: {mcp}"
    );

    let text = audit_text(&fixture);
    for marker in ["error-request-marker-4f8a", "error-data-marker-2e5d"] {
        assert!(
            !text.contains(marker),
            "the audit must never carry a payload body, found {marker}: {text}"
        );
    }
}

/// A JSON-RPC error envelope on a method that is not a `tools/call` is an answer the caller reads,
/// not a tool refusal: `ping`, `initialize` and `tools/list` keep their 200 line and their code.
#[tokio::test]
async fn a_non_tool_error_envelope_keeps_a_200_audit_line() {
    let fixture = Fixture::new("audit-mcp-protocol-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa4)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    for (id, method) in [(21u64, "ping"), (22, "initialize"), (23, "tools/list")] {
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": {},
        });
        let error = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": "no such method" },
        });
        let proxy = send(
            fixture.app(),
            post_json_bearer(
                "/mcp",
                &session,
                json!({ "device_id": device_id, "grant": grant.clone(), "request": request }),
            ),
        );
        let device_side = async {
            let frame = next_json(&mut device).await;
            let reply = json!({ "id": frame["id"].clone(), "error": error.clone() });
            device
                .send(WsMessage::Text(reply.to_string()))
                .await
                .expect("the device answers with an error envelope");
        };
        let ((status, body), ()) = tokio::join!(proxy, device_side);
        assert_eq!(status, StatusCode::OK, "{method}: {body}");

        let lines = audit_lines(&fixture);
        let mcp = lines.last().expect("the mcp line");
        assert_eq!(mcp["kind"], json!("mcp"), "{method}: {mcp}");
        assert_eq!(
            mcp["status"],
            json!(200),
            "{method} is not a tool call: {mcp}"
        );
        assert_eq!(
            mcp["detail"],
            json!("jsonrpc error -32601"),
            "{method}: {mcp}"
        );
        assert!(mcp.get("tool").is_none(), "{method}: {mcp}");
    }
}

/// **A TOOL-LEVEL FAILURE IS NOT A GREEN ROW.** MCP carries it inside a successful exchange —
/// `isError: true` in a 200 result, with the reason in the text — so the old "a result is ok" rule
/// recorded a program that never started as a success. The audit must name the call as failed and
/// keep the device's reason, bounded like every other detail.
#[tokio::test]
async fn a_run_that_cannot_start_is_a_failed_audit_line_with_its_reason() {
    let fixture = Fixture::new("audit-run-missing-program");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5a)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 9,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "audit5-no-such-program" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("runs.exec"),
        "{frame}"
    );
    let reason = "runs.exec: program not found";
    // The device's actual answer to a missing program: a tool-level `isError` result inside the
    // JSON-RPC response, not an error envelope.
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(9), reason, true),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(
        status,
        StatusCode::OK,
        "a tool refusal is still an MCP result: {body}"
    );
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    assert_eq!(
        body["result"]["content"][0]["text"],
        json!(reason),
        "{body}"
    );

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["kind"], json!("mcp"));
    assert_eq!(mcp["tool"], json!("runs.exec"));
    assert_eq!(mcp["status"], json!(424), "not a green row: {mcp}");
    assert_eq!(
        mcp["detail"],
        json!(reason),
        "the audit keeps the device's own reason: {mcp}"
    );
    assert_eq!(
        body["result"]["content"][0]["text"], mcp["detail"],
        "the form shows the reason the audit keeps: the same text, prefixed by the same sentence"
    );
}

/// The device's actual answer for a run that exits 2: a tool-level `isError` whose text is the
/// device's own exited sentence. The audit must record the same verdict and the same reason.
#[tokio::test]
async fn a_run_that_exits_non_zero_is_a_failed_audit_line_from_the_device_iserror() {
    let fixture = Fixture::new("audit-run-exit-2-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5e)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 13,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "sh", "args": ["-c", "exit 2"] },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let reason = "runs.exec: run run-2 exited 2 in 7 ms";
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(13), reason, true),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    assert_eq!(
        body["result"]["content"][0]["text"],
        json!(reason),
        "{body}"
    );

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["tool"], json!("runs.exec"));
    assert_eq!(mcp["status"], json!(424), "exit 2 is not a success: {mcp}");
    assert_eq!(
        mcp["detail"],
        json!(reason),
        "the audit keeps the device's exited sentence: {mcp}"
    );
}

/// A device older than the `isError` rule answers a failed run as an ordinary value; the console
/// reads the exit code itself, so the record is right before the fleet upgrades.
#[tokio::test]
async fn a_run_that_exits_non_zero_is_a_failed_audit_line_even_without_iserror() {
    let fixture = Fixture::new("audit-run-exit-2");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5b)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 10,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "false" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let run = json!({
        "id": "run-2",
        "exit_code": 2,
        "timed_out": false,
        "duration_ms": 7,
        "stdout": "",
        "stderr": "",
        "truncated": false,
        "history_recorded": true,
    });
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(10), &run.to_string(), false),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["isError"],
        json!(false),
        "the old device did not mark it: {body}"
    );

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["tool"], json!("runs.exec"));
    assert_eq!(mcp["status"], json!(424), "exit 2 is not a success: {mcp}");
    assert_eq!(
        mcp["detail"],
        json!("run run-2 exited 2 in 7 ms"),
        "the reason names the exit status: {mcp}"
    );
}

/// A run that exits zero is the one success a run can report: 200, its own sentence, and its exit
/// fact as the detail.
#[tokio::test]
async fn a_run_that_exits_zero_stays_a_successful_line() {
    let fixture = Fixture::new("audit-run-exit-0");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5c)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 11,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "true" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let run = json!({
        "id": "run-0",
        "exit_code": 0,
        "timed_out": false,
        "duration_ms": 3,
        "stdout": "",
        "stderr": "",
        "truncated": false,
        "history_recorded": true,
    });
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(11), &run.to_string(), false),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(false), "{body}");

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["status"], json!(200), "a zero exit is a success: {mcp}");
    assert_eq!(mcp["detail"], json!("run run-0 exited 0 in 3 ms"));
}

/// The live row says the same thing the audit file will: the failure sentence, the failed flag and
/// the reason. The form prefixes the same reason with the same sentence.
#[tokio::test]
async fn a_failed_run_reaches_the_stream_as_a_failure_with_its_reason() {
    let fixture = Fixture::new("activity-run-failure");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5d)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 12,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "audit5-no-such-program" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let reason = "runs.exec: program not found";
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(12), reason, true),
    )
    .await;
    let (status, _) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "Could not run the command").await;
    assert!(
        seen.contains("\"sentence\":\"Could not run the command\""),
        "the row says the same thing the form does: {seen}"
    );
    assert!(
        seen.contains("\"ok\":false"),
        "a tool refusal is a failure: {seen}"
    );
    assert!(
        seen.contains("\"status\":424"),
        "the live row carries the audit's status: {seen}"
    );
    assert!(
        seen.contains(&format!("\"detail\":\"{reason}\"")),
        "the reason reaches the page: {seen}"
    );
}

#[tokio::test]
async fn a_bad_operator_token_is_a_denial_line_not_an_audit_line() {
    let fixture = Fixture::new("denial-bad-operator-token");

    let (status, _) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("bad_operator_token"));
    assert!(
        denied.get("device_id").is_none(),
        "a token refusal names no device: {denied}"
    );
    assert!(
        audit_lines(&fixture).is_empty(),
        "an unauthenticated refusal never reaches the authenticated audit"
    );
}

#[tokio::test]
async fn a_request_without_an_operator_session_is_a_denial_line() {
    let fixture = Fixture::new("denial-bad-session");

    let (status, _) = send(
        fixture.app(),
        post_json(
            "/mcp",
            json!({
                "device_id": "ab".repeat(32),
                "grant": {
                    "grant": {
                        "device_id": "ab".repeat(32),
                        "tools": ["files.read"],
                        "expires_at_ms": START_MS + 60_000,
                        "allow_destructive": false,
                    },
                    "signature": "00".repeat(64),
                },
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("unauthorized"));
    assert!(audit_lines(&fixture).is_empty());
}

#[tokio::test]
async fn a_spent_enrollment_code_is_a_denial_with_the_device_id() {
    let fixture = Fixture::new("denial-spent-code");
    let key = signing_key(0xa4);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (status, _) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));

    // The successful registration is an authenticated action; the replay proves no credential and
    // is a denial.
    let audit = audit_lines(&fixture);
    let kinds: Vec<Value> = audit.iter().map(|line| line["kind"].clone()).collect();
    assert_eq!(
        kinds,
        vec![json!("auth"), json!("enroll"), json!("register")],
        "the sign-in, then the actions it bought"
    );

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(403));
    assert_eq!(denied["detail"], json!("unknown_code"));
    assert_eq!(
        denied["device_id"],
        json!(public_hex(&key)),
        "the denied registration names the key it tried to use"
    );
}

#[tokio::test]
async fn an_expired_grant_is_audited_as_denied_with_its_reason() {
    let fixture = Fixture::new("audit-expired-grant");
    let (device_id, _token) = fixture.register(&signing_key(0xa5)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    fixture.advance_ms(60_000);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("grant_expired"));

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(403));
    assert_eq!(denied["detail"], json!("grant_expired"));
    assert_eq!(denied["device_id"], json!(device_id));
}

#[tokio::test]
async fn a_channel_with_a_bad_device_token_is_a_denial_line() {
    let fixture = Fixture::new("denial-bad-device-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0xa6)).await;

    let error = open_channel(&server, &device_id, &"cd".repeat(32))
        .await
        .expect_err("a wrong device token is refused");
    assert_eq!(http_status(&error), Some(401));

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("bad_device_token"));
    assert_eq!(denied["device_id"], json!(device_id));
    assert_eq!(
        audit_lines(&fixture).len(),
        3,
        "the registration's sign-in, enroll and register lines are the audit lines"
    );
}

#[tokio::test]
async fn the_audit_cap_prunes_the_oldest_lines_and_keeps_the_newest() {
    const CAP: u64 = 200;
    let fixture = Fixture::with_audit_cap("audit-retention", CAP);
    let session = fixture.authenticate().await;
    for _ in 0..40 {
        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({
                    "device_id": "ab".repeat(32),
                    "tools": ["files.read"],
                    "expires_in_s": 60,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let record = summrise_record::Record::open_file(fixture.config.data.join("audit.db"), u64::MAX)
        .expect("the audit record opens");
    assert!(
        record.last_seq() >= 40,
        "every action was recorded: {}",
        record.last_seq()
    );
    assert!(
        record.oldest_seq() > 1,
        "the cap pruned the oldest lines: {}",
        record.oldest_seq()
    );
    assert!(
        !fixture.config.data.join("audit.1.jsonl").exists(),
        "a record has no rotated generation"
    );

    let (status, body) = send(fixture.app(), get("/audit?limit=1000", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of audit lines");
    assert!(!lines.is_empty());
    assert!(
        lines.len() < 40,
        "the pruned lines are not accumulated: {} lines",
        lines.len()
    );
    let newest = record.newest(1).expect("the newest row");
    let newest: Value = serde_json::from_str(&newest[0].json).expect("the newest row is JSON");
    assert_eq!(
        lines[0]["ts_ms"], newest["ts_ms"],
        "the answer starts at the record's newest row"
    );
    assert_eq!(lines[0]["kind"], newest["kind"]);
}

// ---- the audit source -------------------------------------------------------------------------

/// `/audit/source` names the file it reads, its size and the moments of its first and last lines,
/// and the retention rule as the fixture configured it. With no `audit.1.jsonl`, the rotated
/// predecessor is omitted: a page must not draw an older generation the disk does not have.
#[tokio::test]
async fn the_audit_source_reports_the_record_and_omits_a_rotation() {
    const CAP: u64 = 4096;
    let fixture = Fixture::with_audit_cap("audit-source-current", CAP);
    let session = fixture.authenticate().await;
    let lines = vec![
        json!({ "ts_ms": START_MS + 1_000, "kind": "auth", "status": 200 }),
        json!({ "ts_ms": START_MS + 2_000, "kind": "auth", "status": 200 }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["file"], json!("audit.db"));
    assert!(
        body["bytes"].as_u64().is_some_and(|bytes| bytes > 0),
        "the record has a size: {body}"
    );
    assert_eq!(body["oldest_ts_ms"], json!(START_MS + 1_000));
    assert_eq!(body["newest_ts_ms"], json!(START_MS + 2_000));
    assert_eq!(
        body["max_bytes"],
        json!(CAP),
        "the cap is the fixture's configured one, not the 8 MiB default: {body}"
    );
    assert_eq!(
        body["rotations"],
        json!(0),
        "a record has no generations: {body}"
    );
    assert!(
        body.get("rotated").is_none(),
        "no predecessor exists, so the answer must omit it: {body}"
    );
}

/// The size `/audit/source` reports is the quantity the cap governs: the retained rows' JSON
/// bytes, never the SQLite file's page overhead. The budget is a row budget, so a file whose pages
/// push it past `max_bytes` while its rows fit must not read as an over-cap audit.
#[tokio::test]
async fn the_audit_source_size_is_within_its_cap() {
    const CAP: u64 = 2_048;
    let fixture = Fixture::with_audit_cap("audit-source-cap", CAP);
    let session = fixture.authenticate().await;
    for _ in 0..40 {
        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({
                    "device_id": "ab".repeat(32),
                    "tools": ["files.read"],
                    "expires_in_s": 60,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let file_bytes = std::fs::metadata(fixture.config.data.join("audit.db"))
        .expect("the record exists")
        .len();
    assert!(
        file_bytes > CAP,
        "the fixture overflows the cap in pages: {file_bytes} > {CAP}"
    );

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["max_bytes"], json!(CAP));
    let bytes = body["bytes"].as_u64().expect("the answer has a size");
    assert!(bytes > 0, "a record with rows has a size: {body}");
    assert!(
        bytes <= CAP,
        "the reported size is the capped rows, not the file's pages: {body}"
    );

    let record = summrise_record::Record::open_file(fixture.config.data.join("audit.db"), u64::MAX)
        .expect("the audit record opens");
    assert!(
        record.last_seq() >= 40,
        "the sequence is monotonic: {}",
        record.last_seq()
    );
    assert!(
        record.oldest_seq() > 1,
        "the oldest rows were pruned, not the newest: {}",
        record.oldest_seq()
    );
    assert!(
        !record.newest(1).expect("the newest row reads").is_empty(),
        "the newest row is still readable"
    );
}

/// The record's span is its own oldest and newest row, not a generation's: the page states one
/// history, and there is no older file to name.
#[tokio::test]
async fn the_audit_source_reports_the_records_span() {
    let fixture = Fixture::new("audit-source-span");
    let session = fixture.authenticate().await;
    seed_audit_file(
        &fixture,
        "audit.1.jsonl",
        &[
            json!({ "ts_ms": START_MS - 5_000, "kind": "auth", "status": 200 }),
            json!({ "ts_ms": START_MS - 4_000, "kind": "auth", "status": 200 }),
        ],
    );
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[json!({ "ts_ms": START_MS + 1_000, "kind": "auth", "status": 200 })],
    );

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(
        body["oldest_ts_ms"],
        json!(START_MS - 5_000),
        "the record's oldest row, across both old names: {body}"
    );
    assert_eq!(body["newest_ts_ms"], json!(START_MS + 1_000));
    assert!(body.get("rotated").is_none(), "there is one record: {body}");
}

/// A record with rows reports its file; there is no "unreadable generation" to omit, because the
/// record is opened once and its facts come from the handle.
#[tokio::test]
async fn the_audit_source_reports_the_record_it_reads() {
    let fixture = Fixture::new("audit-source-fresh");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["file"], json!("audit.db"));
    assert_eq!(
        body["max_bytes"],
        json!(8 * 1024 * 1024),
        "the retention rule is configured, not read from the record: {body}"
    );
    assert_eq!(body["rotations"], json!(0));
}
